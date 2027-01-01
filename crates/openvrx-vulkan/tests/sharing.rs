//! Two devices that share images, as the runtime and a program do.
#![cfg(target_os = "linux")]

// Drawing needs more of it than sharing.
#[allow(dead_code)]
mod common;

use std::time::{Duration, Instant};

use common::{Bench, PLAIN};
use openvrx_ipc::descriptors::{Contents, Parcel};
use openvrx_ipc::finished::Finished;
use openvrx_ipc::formats::FORMATS;
use openvrx_vulkan::announcer::Announcer;
use openvrx_vulkan::ash::vk::{self, ImageUsageFlags as Usage};
use openvrx_vulkan::share::{allocate, open, Layout};
use openvrx_vulkan::{formats, ImageRequest, Place, Use};

const USAGE: Usage = Usage::from_raw(Usage::COLOR_ATTACHMENT.as_raw() | Usage::SAMPLED.as_raw());

/// What a program gets of it.
fn sent(parcel: &Parcel) -> Contents {
    let contents = parcel.contents();
    Contents { descriptor: contents.descriptor.try_clone().unwrap(), about: contents.about.clone() }
}

fn benches() -> [Bench; 2] {
    [Bench::new().expect("a card"), Bench::new().expect("a card")]
}

#[test]
fn what_a_program_draws_arrives() {
    let [runtime, program] = benches();
    let request = ImageRequest { layers: 2, other_views: true, ..ImageRequest::new([64, 32], PLAIN, USAGE) };
    let images = allocate(&runtime.context, &request, 2).unwrap();
    let (mine, parcel) = &images[1];
    let theirs = open(&program.device, sent(parcel)).unwrap();
    assert_eq!(program.context.read(&theirs, Place::layer(1), [1, 1]).unwrap(), [0; 4], "it begins empty");

    for n in 1..=3u8 {
        // The program has it for itself for a while, and does what it likes.
        program.context.ready_for(&theirs, Use::Target);
        program.context.flush().unwrap();
        program.context.give_back(&theirs, Use::Target);
        program.context.upload(&theirs, Place { layer: 1, mip: 0, at: [63, 31] }, [1, 1], &[n, 2, 3, 4], 4);
        program.context.finish().unwrap();
        assert_eq!(runtime.context.read(mine, Place { layer: 1, mip: 0, at: [63, 31] }, [1, 1]).unwrap(), [n, 2, 3, 4]);
    }
    assert_eq!(runtime.pixels(&images[0].0)[0], [0; 4], "the other one is another one");
}

/// Everything programs may ask for, with all levels, slices and uses.
#[test]
fn every_format_of_the_protocol_can_be_shared() {
    let [runtime, program] = benches();
    for format in &FORMATS {
        let vulkan = formats::from_dxgi(format.texture).unwrap();
        let drawn = if format.depth { Usage::DEPTH_STENCIL_ATTACHMENT } else { Usage::COLOR_ATTACHMENT };
        let request = ImageRequest {
            layers: 2,
            mips: 3,
            other_views: format.texture != format.format && !format.depth,
            ..ImageRequest::new([64, 32], vulkan, Usage::SAMPLED | drawn)
        };
        let (mine, parcel) = allocate(&runtime.context, &request, 1).unwrap_or_else(|error| panic!("{format:?}: {error}")).remove(0);
        let theirs = open(&program.device, sent(&parcel)).unwrap_or_else(|error| panic!("{format:?}: {error}"));
        program.context.fill(&theirs, [1.0; 4]);
        program.context.finish().unwrap();
        let place = Place { layer: 1, mip: 2, at: [15, 7] };
        let there = runtime.context.read(&mine, place, [1, 1]).unwrap();
        assert!(there.len() == format.bytes as usize && there.iter().any(|byte| *byte != 0), "{format:?}: {there:?}");
    }
}

#[test]
fn somebody_elses_card_is_refused() {
    let [runtime, program] = benches();
    let (_, parcel) = allocate(&runtime.context, &ImageRequest::new([8, 8], PLAIN, USAGE), 1).unwrap().remove(0);
    let refused = |change: fn(&mut Layout)| {
        let mut contents = sent(&parcel);
        let mut layout = Layout::from_text(&contents.about).unwrap();
        change(&mut layout);
        contents.about = layout.to_text();
        open(&program.device, contents).expect_err("must be refused").to_string()
    };
    assert!(refused(|layout| layout.card ^= 1).contains("another graphics card"));
    assert!(refused(|layout| layout.driver[0] ^= 1).contains("another Vulkan driver"));
    assert!(refused(|layout| layout.memory_type = 77).contains("wants"));
    assert!(refused(|layout| layout.bytes = 1).contains("wants"));
    assert!(open(&program.device, sent(&parcel)).is_ok());
}

#[test]
fn impossible_images_arent_shared() {
    let runtime = Bench::new().expect("a card");
    let refused = |request: ImageRequest| allocate(&runtime.context, &request, 1).is_err();
    assert!(refused(ImageRequest::new([1 << 20, 8], PLAIN, USAGE)));
    assert!(refused(ImageRequest::new([8, 8], vk::Format::R8G8B8A8_SRGB, USAGE | Usage::DEPTH_STENCIL_ATTACHMENT)));
}

/// The runtime learns when a frame is finished, in order, and after the
/// announcer is gone too.
#[test]
fn finished_frames_are_announced() {
    let bench = Bench::new().expect("a card");
    let runtime = Finished::create().unwrap();
    let announcer = Announcer::new(&bench.device, Finished::open(runtime.descriptor().unwrap()).unwrap()).unwrap();
    let image = bench.image([512, 512]);
    for number in 1..=20 {
        bench.context.fill(&image, [number as f32 / 20.0; 4]);
        bench.context.flush().unwrap();
        announcer.signal(number).unwrap();
        assert!(runtime.number() <= number);
    }
    let start = Instant::now();
    while runtime.number() < 20 {
        assert!(start.elapsed() < Duration::from_secs(5), "still at {}", runtime.number());
        std::thread::yield_now();
    }
    assert_eq!(bench.context.done(), bench.context.submitted());
    bench.context.fill(&image, [0.0; 4]);
    bench.context.flush().unwrap();
    announcer.signal(21).unwrap();
    drop(announcer);
    assert_eq!(runtime.number(), 21);
}
