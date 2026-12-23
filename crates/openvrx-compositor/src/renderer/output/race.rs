//! How long the compositor's pictures take while another program keeps the
//! graphics card busy.  Both measure or load the card of this PC, so they only
//! run by name:
//!
//! ```text
//! cargo test -p openvrx-compositor --lib --features renderer,testing -- --ignored --nocapture pictures_get_through
//! ```

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use openvrx_core::display::DisplayGeometry;
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::shared::Placement;
use windows::Win32::Graphics::Direct3D11::{ID3D11Fence, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;

use super::monitor::tests::panel;
use crate::gpu::{handle, AdapterChoice, Gpu, Rank};
use crate::renderer::output::shared::Finish;
use crate::renderer::paint::shaders::Compiled;
use crate::renderer::paint::tests::bench::Bench;
use crate::renderer::paint::tools::{target_view, texture, TextureRequest};
use crate::renderer::paint::{Canvas, Painter};
use crate::renderer::picture::Picture;
use crate::renderer::wait::{Precedence, Signal, Sleeper};

/// How long the other program's frames take, in milliseconds.
const LOAD: &str = "OPENVRX_TEST_LOAD_MS";
/// How long it runs.
const LOAD_LASTS: Duration = Duration::from_secs(14);
const REFRESH_NS: u64 = 11_169_515;

/// A card with the display of a real headset and eye images of this size,
/// without the debug layer.
fn bench(size: [u32; 2]) -> windows::core::Result<Bench> {
    let gpu = Gpu::new(AdapterChoice::First, false)?;
    let painter = Painter::new(&gpu, &Compiled::get().expect("the shaders compile"))?;
    let canvas = Canvas::new(&gpu, &Arc::new(DisplayGeometry { recommended_size: size, ..panel(0, None, false) }))?;
    let mut bench = Bench { gpu, painter, canvas, picture: Picture { world_weight: 1.0, ..Picture::default() } };
    bench.look(Placement::default());
    let image = bench.encoded([1512, 1680], |x, y| [x as u8, y as u8, (x ^ y) as u8, 255]);
    bench.picture.world.push(Bench::view(image, Placement::default()));
    Ok(bench)
}

/// The other program.  Says when it has begun.
#[test]
#[ignore = "keeps the graphics card busy; started by the test below"]
fn keep_the_card_busy() {
    let Some(wanted_ms) = std::env::var(LOAD).ok().and_then(|ms| ms.parse::<f64>().ok()) else { return };
    // So large that it is the card that has to work, not the processor.
    let bench = bench([3072; 2]).expect("the other test had a card too");
    let mut finish = Finish::new(&bench.gpu).expect("a fence");
    let mut frame = |pictures: u32| {
        (0..pictures).for_each(|_| bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works"));
        finish.send().expect("the card takes it")
    };
    let mut pictures = 4;
    for _ in 0..30 {
        let began_ns = shared_now_ns();
        frame(pictures).wait().expect("the card works");
        let took_ms = (shared_now_ns() - began_ns) as f64 / 1e6;
        pictures = ((f64::from(pictures) * (wanted_ms / took_ms).clamp(0.5, 2.0)) as u32).max(1);
    }
    println!("busy");
    let (sleeper, end_ns) = (Sleeper::new(), shared_now_ns() + LOAD_LASTS.as_nanos() as u64);
    let mut next_ns = shared_now_ns();
    let mut last = frame(pictures);
    while shared_now_ns() < end_ns {
        next_ns = (next_ns + 1_000_000_000 / 90).max(shared_now_ns());
        let newest = frame(pictures);
        last.wait().expect("the card works");
        last = newest;
        sleeper.until(next_ns);
    }
}

/// Draw pictures and copy them on another device, as for NVIDIA's direct mode.
/// Returns how long each took, in order of that.
fn race(bench: &Bench, count: usize) -> Vec<u64> {
    let request = openvrx_ipc::session::SwapchainRequest::new(2160, 1200, 1, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB.0 as u32);
    let image = bench.gpu.create_shared_images(&request).expect("an image").remove(0);
    let view = target_view(&bench.gpu, &image.texture, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 1).expect("a view");
    let drawn = bench.gpu.create_shared_fence().expect("a fence");
    let other = Gpu::new(AdapterChoice::Luid(bench.gpu.luid), false).expect("a second device");
    bench.gpu.go_first().and_then(|()| other.go_first()).expect("Windows takes the priority");
    let request = TextureRequest { size: [2160, 1200], format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, samples: 1, bind: D3D11_BIND_RENDER_TARGET.0 };
    let surface = texture(&other, request).expect("a texture");
    let copied = other.create_shared_fence().expect("a fence");
    let done = Signal::new().expect("an event");
    let mut ready: Option<ID3D11Fence> = None;
    // SAFETY: plain COM calls with handles of things that exist.
    let source: ID3D11Texture2D = unsafe {
        other.device.OpenSharedFence(handle(drawn.handle()), &mut ready).expect("the fence opens");
        other.device.OpenSharedResource1(handle(image.handle())).expect("the image opens")
    };
    let ready = ready.expect("a fence");
    let (sleeper, mut next_ns, mut took) = (Sleeper::new(), shared_now_ns(), Vec::new());
    for number in 1..=count as u64 {
        next_ns = (next_ns + REFRESH_NS).max(shared_now_ns());
        sleeper.until(next_ns);
        let began_ns = shared_now_ns();
        bench.painter.draw(&bench.canvas, &bench.picture).expect("drawing works");
        bench.painter.show(&bench.canvas, &view, [2160, 1200]).expect("the lens pass works");
        // SAFETY: plain COM calls on the thread that has both contexts.
        unsafe {
            bench.gpu.context.Signal(&drawn.fence, number).expect("a signal");
            bench.gpu.context.Flush();
            other.context.Wait(&ready, number).expect("the card can wait");
            other.context.CopyResource(&surface, &source);
            other.context.Signal(&copied.fence, number).expect("a signal");
            other.context.Flush();
            copied.fence.SetEventOnCompletion(number, done.handle()).expect("an event");
        }
        done.wait(Some(Duration::from_secs(1)));
        took.push(shared_now_ns() - began_ns);
    }
    took.sort_unstable();
    took
}

/// With the rank that is used for panels, a game that nearly fills the refresh
/// must not keep the compositor from it.
#[test]
#[ignore = "measures the graphics card, which needs a PC that does nothing else"]
fn pictures_get_through_a_busy_card() {
    let bench = match bench([1512, 1680]) {
        Ok(bench) => bench,
        Err(e) => return eprintln!("skipped: there is no graphics card to try it on ({e})"),
    };
    let _precedence = Precedence::take();
    let measure = |rank: Rank, load: &str| {
        let got = rank.take();
        let took = race(&bench, 270);
        let at = |share: f64| took[((took.len() - 1) as f64 * share) as usize] as f64 / 1e6;
        eprintln!("{load}, {got:?}: middle {:.2} ms, 95 % {:.2}, 99 % {:.2}, most {:.2}", at(0.5), at(0.95), at(0.99), at(1.0));
        (got, at(0.99))
    };
    let _ = measure(Rank::High, "idle card");
    let program = std::env::current_exe().expect("this program");
    let mut game = Command::new(program)
        .args(["--exact", "renderer::output::race::keep_the_card_busy", "--ignored", "--nocapture"])
        .env(LOAD, "10")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("it starts");
    let said = std::io::BufRead::lines(std::io::BufReader::new(game.stdout.take().expect("its output")));
    assert!(said.map_while(Result::ok).any(|line| line.contains("busy")), "it never began");
    let (_, high_ms) = measure(Rank::High, "frames of 10 ms");
    let (got, realtime_ms) = measure(Rank::Realtime, "frames of 10 ms");
    game.wait().expect("it ends");
    if got == Ok(Rank::Realtime) {
        assert!(realtime_ms < 5.0 && realtime_ms < high_ms, "{realtime_ms} ms, and {high_ms} with the lower rank");
    }
}
