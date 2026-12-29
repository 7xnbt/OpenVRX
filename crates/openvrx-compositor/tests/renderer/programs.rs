//! Programs that behave.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use glam::{Quat, Vec3};
use openvrx_compositor::api::CompositorApi;
use openvrx_config::{MotionSmoothing, OutputChoice, RuntimeConfig};
use openvrx_core::pose::Pose;
use openvrx_ipc::session::SwapchainRequest;
use openvrx_ipc::shared::{FrameSubmission, FrameTicket};
use openvrx_sessions::testing::{wait_until, HEADSET};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device1, ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::core::Interface;

use crate::common::{close, create_device, Program, Room, RGBA8_SRGB, SECOND};

const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const WHITE: [f32; 4] = [1.0; 4];
const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

#[test]
fn without_a_program_there_is_a_place_to_stand() {
    let room = Room::start();
    let image = room.see("a place", |image| image.at(100, 10) != [0, 0, 0]);
    image.save("place");
    let (sky, ground) = (image.at(100, 5), image.at(100, 195));
    assert!(sky[2] > sky[0], "the sky is blue: {sky:?}");
    assert!(ground[0] > ground[2], "the ground is sand: {ground:?}");
    let status = room.renderer.status();
    assert_eq!((status.presenting, status.problem, status.render_size), (false, None, [200, 200]));
}

#[test]
fn what_a_program_draws_is_seen() {
    let room = Room::start();
    let program = Program::scene("draws");
    let chain = program.swapchain(200, 200, 2);
    // Fades in within half a second.
    for _ in 0..60 {
        program.frame(&chain, [(RED, &[([100, 50, 200, 100], BLACK)]), (GREEN, &[])]).expect("a frame");
    }
    let image = room.eyes();
    image.save("program");
    assert!(close(image.at(50, 150), [255, 0, 0]), "{:?}", image.at(50, 150));
    assert!(close(image.at(150, 75), [0, 0, 0]), "{:?}", image.at(150, 75));
    assert!(close(image.at(300, 150), [0, 255, 0]), "{:?}", image.at(300, 150));
    drop((chain, program));
    room.see("the place again", |image| image.at(100, 10)[2] > 200);
}

#[test]
fn a_program_gets_a_ticket_for_every_refresh_and_none_beyond_its_limit() {
    let room = Room::start();
    let program = Program::scene("paced");
    let chain = program.swapchain(64, 64, 2);
    let run = |frames: usize| -> Vec<FrameTicket> {
        (0..frames).map(|_| program.frame(&chain, [(RED, &[]), (RED, &[])]).expect("a frame").1).collect()
    };
    // The rate at which frames light up is exact; how many of them a busy PC
    // gets done isn't.
    let rate = |tickets: &[FrameTicket]| {
        let first = tickets.first().expect("a ticket").display_time_ns;
        let last = tickets.last().expect("a ticket").display_time_ns;
        (tickets.len() - 1) as f64 * 1e9 / (last - first) as f64
    };
    run(20);
    let tickets = run(90);
    let hz = rate(&tickets);
    assert!((60.0..90.5).contains(&hz), "{hz} frames per second at 90 Hz");
    assert!(tickets.windows(2).all(|t| t[1].display_time_ns > t[0].display_time_ns), "time never stands still");
    assert!(tickets.iter().all(|t| t.period_ns.abs_diff(11_111_111) < 100_000), "{:?}", tickets[0]);

    let mut config = RuntimeConfig { output: OutputChoice::Nothing, ..RuntimeConfig::default() };
    config.environment.steamvr_background = String::new();
    config.compositor.frame_rate_cap = 45.0;
    room.test.manager.set_config(&config);
    wait_until("the limit is in force", || program.session.limits().frame_rate_cap == 45.0);
    run(10);
    let tickets = run(45);
    let hz = rate(&tickets);
    assert!((35.0..45.5).contains(&hz), "{hz} frames per second with a limit of 45");
    assert!(tickets.iter().all(|t| t.period_ns.abs_diff(22_222_222) < 200_000), "{:?}", tickets[0]);

    // Motion smoothing at half the rate is such a limit too, and makes the
    // pictures in between.
    config.compositor.frame_rate_cap = 0.0;
    config.compositor.set_smoothing(MotionSmoothing::HalfRate);
    room.test.manager.set_config(&config);
    wait_until("motion smoothing is in force", || program.session.limits().frame_rate_cap == 0.0);
    run(10);
    let tickets = run(45);
    let hz = rate(&tickets);
    assert!((30.0..45.5).contains(&hz), "{hz} frames per second at half the rate");
}

#[test]
fn frames_that_take_about_a_refresh_are_all_shown() {
    /// Refreshes until the compositor knows the program, and those that count.
    const SETTLING: usize = 200;
    const COUNTED: usize = 400;
    let _room = Room::start();
    let program = Program::scene("takes-a-refresh");
    // Stands for the graphics card: it finishes one frame after the other.
    let (hand_over, frames) = std::sync::mpsc::channel::<Duration>();
    let lost = std::thread::scope(|threads| {
        let program = &program;
        threads.spawn(move || {
            for work in frames {
                std::thread::sleep(work);
                program.session.signal(&program.graphics).expect("the fence can be signalled");
            }
        });
        let mut before = program.session.stats();
        for frame in 0..SETTLING + COUNTED {
            if frame == SETTLING {
                before = program.session.stats();
            }
            let ticket = program.session.wait_frame(2 * SECOND).expect("a ticket");
            program.session.begin_frame(ticket.index);
            std::thread::sleep(Duration::from_millis(3));
            let submission =
                FrameSubmission { frame: ticket.index, display_time_ns: ticket.display_time_ns, fence_value: frame as u64 + 1, ..Default::default() };
            program.session.submit(submission);
            // Now ready just before the next pick-up, now just after it.
            hand_over.send(Duration::from_micros([5000, 8500, 6000, 7500][frame % 4])).expect("the card works");
        }
        drop(hand_over);
        let after = program.session.stats();
        println!("{before:?} {after:?}");
        after.reprojected - before.reprojected
    });
    // A busy PC may be late now and then.
    assert!(lost < COUNTED as u64 / 10, "{lost} refreshes without a new frame while {COUNTED} were drawn");
}

#[test]
fn nobody_ever_sees_a_program_draw() {
    let room = Room::start();
    let over = AtomicBool::new(false);
    let ready = AtomicBool::new(false);
    std::thread::scope(|threads| {
        let game = threads.spawn(|| {
            let program = Program::scene("draws-slowly");
            // Two images: there is never one to spare.
            let chain = program.open(SwapchainRequest { images: 2, ..SwapchainRequest::new(200, 200, 2, RGBA8_SRGB) });
            let mut frames = 0;
            while !over.load(Ordering::Acquire) {
                let ticket = program.session.wait_frame(2 * SECOND).expect("a ticket");
                program.session.begin_frame(ticket.index);
                // As soon as it gets an image, it fills that with something
                // nobody may see.
                let image = chain.swapchain.next_image(2 * SECOND).expect("an image");
                for slice in 0..2 {
                    program.paint(&chain, image, slice, (BLUE, &[]));
                }
                unsafe { program.context.Flush() };
                std::thread::sleep(Duration::from_millis(2));
                let head = program.head(&ticket);
                program.submit_image(&ticket, &chain, image, [(RED, &[]), (RED, &[])], &head).expect("a frame");
                frames += 1;
                ready.store(frames > 50, Ordering::Release);
            }
            frames
        });
        wait_until("the program is seen", || ready.load(Ordering::Acquire) || game.is_finished());
        let start = Instant::now();
        let mut pictures = 0;
        while pictures < 60 && start.elapsed() < 5 * SECOND && !game.is_finished() {
            let image = room.eyes();
            pictures += 1;
            let spot = (0..400).step_by(8).map(|x| image.at(x, 100)).find(|c| !close(*c, [255, 0, 0]));
            if let Some(color) = spot {
                over.store(true, Ordering::Release);
                panic!("picture {pictures} shows an unfinished image: {color:?}");
            }
        }
        over.store(true, Ordering::Release);
        let frames = game.join().expect("the program ends well");
        assert!(pictures > 10, "only {pictures} pictures were looked at, of {frames} frames");
    });
}

#[test]
fn an_old_frame_stays_where_it_is_when_the_head_turns() {
    let room = Room::start();
    let program = Program::scene("turns");
    let chain = program.swapchain(200, 200, 2);
    let pole: &[_] = &[([98, 0, 102, 200], WHITE)];
    for _ in 0..60 {
        program.frame(&chain, [(BLACK, pole), (BLACK, pole)]).expect("a frame");
    }
    // From here on the program is busy, and the head turns 20 degrees to the
    // left: what was ahead is to the right now.
    let angle = 20f32.to_radians();
    room.test.set_pose(HEADSET, Pose { position: Vec3::new(0.0, 1.7, 0.0), orientation: Quat::from_rotation_y(angle), ..Pose::identity_valid() });
    let expected = 100.0 + 100.0 * angle.tan();
    let middle = |image: &crate::common::Image| {
        let lit: Vec<u32> = (0..200).filter(|x| image.at(*x, 100)[1] > 188).collect();
        Some((lit.first()? + lit.last()? + 1) as f32 / 2.0)
    };
    let image = room.see("the pole at the right", |image| middle(image).is_some_and(|x| x > 110.0));
    let found = middle(&image).expect("a pole");
    assert!((found - expected).abs() <= 1.0, "the pole is at {found} instead of {expected}");
}

#[test]
fn a_mirror_texture_shows_another_device_what_an_eye_sees() {
    let room = Room::start();
    let program = Program::scene("mirrored");
    let chain = program.swapchain(200, 200, 2);
    let mirrors = [0, 1].map(|eye| room.renderer.open_mirror(eye).expect("a texture"));
    assert_eq!(room.renderer.open_mirror(0).expect("the same"), mirrors[0]);
    assert!(room.renderer.open_mirror(2).is_err());
    let (device, context) = create_device(room.renderer.adapter_luid().expect("a device"));
    let device: ID3D11Device1 = device.cast().expect("Direct3D 11.1");
    let read = |eye: usize| -> [u8; 4] {
        // SAFETY of the calls: the handle belongs to a texture that exists,
        // and the mapped row has 200 pixels.
        unsafe {
            let shared: ID3D11Texture2D = device.OpenSharedResource1(openvrx_compositor::gpu::handle(mirrors[eye].handle)).expect("it opens");
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            shared.GetDesc(&mut desc);
            assert_eq!([desc.Width, desc.Height], mirrors[eye].size);
            (desc.Usage, desc.BindFlags, desc.MiscFlags) = (D3D11_USAGE_STAGING, 0, 0);
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut copy = None;
            device.CreateTexture2D(&desc, None, Some(&mut copy)).expect("a copy");
            let copy = copy.expect("a copy");
            context.CopyResource(&copy, &shared);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).expect("it can be read");
            let pixel = *mapped.pData.cast::<u8>().add(100 * mapped.RowPitch as usize + 50 * 4).cast::<[u8; 4]>();
            context.Unmap(&copy, 0);
            pixel
        }
    };
    let start = Instant::now();
    loop {
        for _ in 0..10 {
            program.frame(&chain, [(RED, &[]), (GREEN, &[])]).expect("a frame");
        }
        if [read(0), read(1)] == [[255, 0, 0, 255], [0, 255, 0, 255]] {
            break;
        }
        assert!(start.elapsed() < 10 * SECOND, "{:?} {:?}", read(0), read(1));
    }
    room.renderer.close_mirrors();
}
