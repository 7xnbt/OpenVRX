//! Drawing and copying on a real driver, with the compositor's own programs.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Bench, GAMMA, PLAIN};
use openvrx_vulkan::ash::vk;
use openvrx_vulkan::{
    Blend, Buffer, CardChoice, Clock, Context, Device, Edge, Image, ImageRequest, Instance, Marks, Place, Program, ProgramRequest, Rank, Reading,
    Sampler, SamplerRequest, Shader, Submit, TargetKind, Use, Vertices, View, ViewRequest,
};

macro_rules! shader {
    ($bench:expr, $name:literal) => {
        Shader::new(
            &$bench.device,
            include_bytes!(concat!("../../openvrx-compositor/src/renderer/shaders/spirv/", $name, ".spv")),
            $name,
        )
        .expect($name)
    };
}

/// `cbuffer Final` of `lens.hlsl`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Final {
    from: [f32; 4],
    into: [f32; 4],
    paint: [f32; 4],
    texels: [f32; 4],
}

fn program(bench: &Bench, pixel: Arc<Shader>, blend: Blend, marks: Marks) -> Arc<Program> {
    bench.context.program(ProgramRequest {
        name: "test",
        vertex: shader!(bench, "full_vs"),
        pixel: Some(pixel),
        blend,
        depth: None,
        marks,
        vertices: None,
        strip: true,
    })
}

/// Fill the target's area with a colour.
fn paint(bench: &Bench, program: &Arc<Program>, color: [f32; 4]) {
    bench.context.use_program(program);
    bench.context.constants(1, &Final { paint: color, ..Default::default() });
    bench.context.draw(3, 1);
}

/// Show an image of the size `size` in `into` of the target.
fn show(bench: &Bench, program: &Arc<Program>, image: Option<&View>, size: [u32; 2], into: [f32; 4]) {
    bench.context.use_program(program);
    let [x, y, width, height] = into;
    let texels = [size[0] as f32, size[1] as f32, 0.0, 0.0];
    bench.context.constants(1, &Final { from: [0.0, 0.0, 1.0, 1.0], into: [x, y, 1.0 / width, 1.0 / height], texels, ..Default::default() });
    bench.context.image(0, image);
    bench.context.draw(3, 1);
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const CLEAR: [u8; 4] = [0; 4];

#[test]
fn pixels_go_there_and_back() {
    let Some(bench) = Bench::new() else { return };
    let image = bench.image([8, 4]);
    // Rows with something behind them that doesn't belong there.
    let row = |n: u8| (0..8).flat_map(move |x| [n, x, 7, 255]).chain([99; 5]);
    let pixels: Vec<u8> = (0..4).flat_map(row).collect();
    bench.context.upload(&image, Place::default(), [8, 4], &pixels, 37);
    let there = bench.pixels(&image);
    assert_eq!((there[0], there[8 + 3], there[31]), ([0, 0, 7, 255], [1, 3, 7, 255], [3, 7, 7, 255]));

    let other = bench.image([8, 4]);
    bench.context.fill(&other, [0.0, 0.0, 1.0, 1.0]);
    let (from, into) = (Place { at: [2, 1], ..Default::default() }, Place { at: [4, 2], ..Default::default() });
    bench.context.copy(&image, from, &other, into, [3, 2]);
    let there = bench.pixels(&other);
    assert_eq!((there[0], there[2 * 8 + 4], there[3 * 8 + 6], there[3 * 8 + 7]), (BLUE, [1, 2, 7, 255], [2, 4, 7, 255], BLUE));
}

/// For whoever can't wait: the pixels are there when the card is done.
#[test]
fn pixels_come_back_later() {
    let Some(bench) = Bench::new() else { return };
    let image = bench.image([8, 4]);
    let mut reading = Reading::new(&bench.device);
    assert!(reading.pixels(&bench.context).is_none(), "nobody asked for any");
    // The second time it is the same memory, and the third time a smaller part.
    for (n, size) in [(1u8, [8, 4]), (2, [8, 4]), (3, [2, 2])] {
        bench.context.fill(&image, [f32::from(n) / 255.0, 0.0, 0.0, 1.0]);
        bench.context.read_later(&image, Place::default(), size, &mut reading).unwrap();
        assert!(reading.pixels(&bench.context).is_none(), "it wasn't handed over yet");
        let work = bench.context.flush().unwrap();
        assert!(bench.context.wait(work, Duration::from_secs(5)).unwrap());
        let pixels = reading.pixels(&bench.context).expect("they are there");
        assert_eq!((pixels.len() as u32, &pixels[..4]), (size[0] * size[1] * 4, &[n, 0, 0, 255][..]));
    }
    assert!(reading.pixels(&Context::new(&bench.device).unwrap()).is_none(), "another context knows nothing of it");
    assert!(bench.context.read_later(&image, Place::default(), [9, 4], &mut reading).is_err());
    assert!(reading.pixels(&bench.context).is_none(), "the last ones are gone");
}

/// Whoever draws for a display doesn't hand the work over itself.
#[test]
fn semaphores_wait_for_the_next_flush() {
    let Some(bench) = Bench::new() else { return };
    let calls = bench.device.raw();
    // SAFETY: plain call; it is destroyed below, when nothing uses it any more.
    let semaphore = unsafe { calls.create_semaphore(&vk::SemaphoreCreateInfo::default(), None) }.unwrap();
    let image = bench.image([4, 4]);
    let signal = || bench.context.around_next(Submit { signal: &[semaphore], ..Default::default() });
    let wait = || bench.context.around_next(Submit { wait: &[(semaphore, vk::PipelineStageFlags::TRANSFER)], ..Default::default() });
    signal();
    bench.context.fill(&image, [1.0, 0.0, 0.0, 1.0]);
    let first = bench.context.flush().unwrap();
    // Something goes wrong in the work that waits: the next one does instead, or
    // the semaphore could never be used again.
    wait();
    bench.context.copy(&image, Place::default(), &image, Place::default(), [4, 4]);
    assert!(bench.context.flush().is_err());
    let second = bench.context.flush().unwrap();
    assert_eq!(second, first, "nothing was left to do");
    bench.context.fill(&image, [0.0, 0.0, 1.0, 1.0]);
    bench.context.flush().unwrap();
    signal();
    bench.context.flush().unwrap();
    wait();
    assert_eq!(bench.pixels(&image)[0], BLUE);
    bench.context.finish().unwrap();
    // SAFETY: the card is done with it.
    unsafe { calls.destroy_semaphore(semaphore, None) };
}

#[test]
fn what_cant_be_done_is_reported_and_leaves_nothing_behind() {
    let Some(bench) = Bench::new() else { return };
    let image = bench.image([4, 4]);
    bench.context.fill(&image, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(bench.pixels(&image)[0], RED);
    // The rest of that work is dropped with it.
    bench.context.fill(&image, [0.0, 0.0, 1.0, 1.0]);
    bench.context.copy(&image, Place::default(), &bench.image([2, 2]), Place::default(), [4, 4]);
    let error = bench.context.flush().unwrap_err();
    assert!(error.to_string().contains("can't be copied"), "{error}");
    assert_eq!(bench.pixels(&image)[0], RED);
    assert!(bench.context.read(&image, Place { mip: 1, ..Default::default() }, [1, 1]).is_err());
    assert!(View::new(&image, &ViewRequest::slice(PLAIN, 1, 1)).is_err());
    assert!(View::new(&image, &ViewRequest::plain(&image, vk::Format::R8G8B8A8_SRGB)).is_ok());
}

/// The first row is on top, for what is drawn and for what is looked at.
#[test]
fn images_the_card_cant_have_are_refused() {
    let bench = Bench::new().expect("a card");
    let most = bench.device.limits().max_image_dimension2_d;
    let make = |size: [u32; 2]| Image::new(&bench.device, &ImageRequest::new(size, PLAIN, vk::ImageUsageFlags::SAMPLED)).map(|_| ());
    make([most, 1]).expect("the widest there is");
    let error = make([1, most + 1]).expect_err("too high").to_string();
    assert!(error.contains(&(most + 1).to_string()), "{error}");
    make([0, 1]).expect_err("nothing");
}

#[test]
fn the_picture_is_the_right_way_up() {
    let Some(bench) = Bench::new() else { return };
    let (image, target) = (bench.image([4, 4]), bench.image([8, 8]));
    let (color, copy) = (program(&bench, shader!(bench, "color_ps"), Blend::Replace, Marks::Ignored), copying(&bench));
    let view = bench.view(&image, PLAIN);
    bench.context.target(Some(&view), None, [0.0, 0.0, 4.0, 4.0]);
    bench.context.clear(&view, [0.0; 4]);
    bench.context.target(Some(&view), None, [0.0, 0.0, 2.0, 1.0]);
    paint(&bench, &color, [1.0, 0.0, 0.0, 1.0]);
    let there = bench.pixels(&image);
    assert_eq!((there[0], there[1], there[2], there[4], there[12]), (RED, RED, CLEAR, CLEAR, CLEAR));

    let into = bench.view(&target, PLAIN);
    bench.context.target(Some(&into), None, [0.0, 0.0, 8.0, 8.0]);
    show(&bench, &copy, Some(&view), [4, 4], [0.0, 0.0, 8.0, 8.0]);
    let there = bench.pixels(&target);
    assert_eq!((there[0], there[7 * 8][0], there[7][0]), (RED, 0, 0));
}

fn copying(bench: &Bench) -> Arc<Program> {
    program(bench, shader!(bench, "copy_ps"), Blend::Replace, Marks::Ignored)
}

#[test]
fn views_encode_and_decode_the_gamma() {
    let Some(bench) = Bench::new() else { return };
    let (image, target) = (bench.image([2, 2]), bench.image([2, 2]));
    let color = program(&bench, shader!(bench, "color_ps"), Blend::Replace, Marks::Ignored);
    let (encoding, area) = (bench.view(&image, GAMMA), [0.0, 0.0, 2.0, 2.0]);
    bench.context.target(Some(&encoding), None, area);
    paint(&bench, &color, [0.5, 0.5, 0.5, 0.5]);
    let there = bench.pixels(&image)[0];
    assert!((187..=189).contains(&there[0]) && (127..=128).contains(&there[3]), "{there:?}");
    // And the other way round.
    bench.context.target(Some(&bench.view(&target, PLAIN)), None, area);
    show(&bench, &copying(&bench), Some(&encoding), [2, 2], area);
    let there = bench.pixels(&target)[0];
    assert!((126..=129).contains(&there[0]), "{there:?}");
}

#[test]
fn an_image_that_is_missing_or_drawn_to_is_black() {
    let Some(bench) = Bench::new() else { return };
    let target = bench.image([2, 2]);
    let (view, area, copy) = (bench.view(&target, PLAIN), [0.0, 0.0, 2.0, 2.0], copying(&bench));
    for image in [None, Some(&view)] {
        bench.context.fill(&target, [1.0; 4]);
        bench.context.target(Some(&view), None, area);
        show(&bench, &copy, image, [2, 2], area);
        assert_eq!(bench.pixels(&target)[0], [0, 0, 0, 255]);
    }
    // One that was looked at becomes the target.
    let other = bench.image([2, 2]);
    bench.context.fill(&other, [1.0; 4]);
    bench.context.image(0, Some(&bench.view(&other, PLAIN)));
    bench.context.target(Some(&bench.view(&other, GAMMA)), None, area);
    bench.context.draw(3, 1);
    assert_eq!(bench.pixels(&other)[0], [0, 0, 0, 255]);
}

#[test]
fn marks_keep_things_from_being_drawn() {
    let Some(bench) = Bench::new() else { return };
    let target = bench.image([4, 4]);
    let distances = [vk::Format::D24_UNORM_S8_UINT, vk::Format::D32_SFLOAT_S8_UINT].into_iter().find_map(|format| {
        let image = Image::new(&bench.device, &ImageRequest::new([4, 4], format, vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT)).ok()?;
        View::new(&image, &ViewRequest::plain(&image, format)).ok()
    });
    let distances = distances.expect("one of them is there everywhere");
    let marking = bench.context.program(ProgramRequest {
        name: "marks",
        vertex: shader!(bench, "hidden_vs"),
        pixel: None,
        blend: Blend::Nothing,
        depth: None,
        marks: Marks::Set,
        vertices: Some(Vertices { stride: 8, parts: &[(vk::Format::R32G32_SFLOAT, 0)] }),
        strip: false,
    });
    let color = |marks| program(&bench, shader!(bench, "color_ps"), Blend::Replace, marks);
    let (respecting, ignoring) = (color(Marks::Respected), color(Marks::Ignored));
    // The left half, as two triangles with indices.
    let corners = [[0.0f32, 0.0], [0.5, 0.0], [0.0, 1.0], [0.5, 1.0]];
    let vertices = Buffer::with(&bench.device, &corners, vk::BufferUsageFlags::VERTEX_BUFFER).unwrap();
    let indices = Buffer::with(&bench.device, &[0u32, 1, 2, 2, 1, 3], vk::BufferUsageFlags::INDEX_BUFFER).unwrap();

    let (view, area) = (bench.view(&target, PLAIN), [0.0, 0.0, 4.0, 4.0]);
    bench.context.target(Some(&view), Some(&distances), area);
    bench.context.clear(&view, [0.0; 4]);
    bench.context.clear_depth(&distances);
    bench.context.use_program(&marking);
    bench.context.draw_vertices(&vertices, Some(&indices), 6);
    paint(&bench, &respecting, [1.0, 0.0, 0.0, 1.0]);
    let there = bench.pixels(&target);
    assert_eq!((there[0], there[1], there[2], there[3], there[13], there[14]), (CLEAR, CLEAR, RED, RED, CLEAR, RED));
    // The target stays, also after a flush.
    bench.context.target(Some(&view), Some(&distances), area);
    paint(&bench, &ignoring, [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(bench.pixels(&target)[0], BLUE);
    // Forgotten in the middle of drawing.
    bench.context.target(Some(&view), Some(&distances), area);
    paint(&bench, &ignoring, [0.0, 0.0, 1.0, 1.0]);
    bench.context.clear_depth(&distances);
    bench.context.clear(&view, [0.0; 4]);
    paint(&bench, &respecting, [1.0, 0.0, 0.0, 1.0]);
    assert!(bench.pixels(&target).iter().all(|pixel| *pixel == RED));

    // More vertices than there are would read somebody else's memory.
    bench.context.use_program(&marking);
    bench.context.target(None, Some(&distances), area);
    bench.context.draw_vertices(&vertices, None, 5);
    assert!(bench.context.flush().is_err());
}

/// As an interface is drawn: many small meshes in one buffer, each with its own
/// part of the target.
#[test]
fn parts_of_a_buffer_are_drawn_within_a_part_of_the_target() {
    let Some(bench) = Bench::new() else { return };
    let target = bench.image([4, 4]);
    let program = bench.context.program(ProgramRequest {
        name: "parts",
        vertex: shader!(bench, "hidden_vs"),
        pixel: Some(shader!(bench, "color_ps")),
        blend: Blend::Replace,
        depth: None,
        marks: Marks::Ignored,
        vertices: Some(Vertices { stride: 8, parts: &[(vk::Format::R32G32_SFLOAT, 0)] }),
        strip: false,
    });
    // Two triangles that cover everything, and one that covers nothing before
    // them.
    let mut vertices = Buffer::with(&bench.device, &[[9.0f32; 2]; 7], vk::BufferUsageFlags::VERTEX_BUFFER).unwrap();
    let mut indices = Buffer::with(&bench.device, &[0u32; 9], vk::BufferUsageFlags::INDEX_BUFFER).unwrap();
    let whole = [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
    assert!(Arc::get_mut(&mut vertices).unwrap().fill(&[&[[0.0f32, 0.0]; 3][..], &whole]));
    assert!(Arc::get_mut(&mut indices).unwrap().fill(&[&[0u32, 1, 2][..], &[0, 1, 2, 2, 1, 3]]));
    assert!(!Arc::get_mut(&mut indices).unwrap().fill(&[&[0u32; 10][..]]), "it has no room for them");

    let view = bench.view(&target, PLAIN);
    let paint = |color, clip| {
        bench.context.constants(1, &Final { paint: color, ..Default::default() });
        bench.context.clip(clip);
        bench.context.draw_part(&vertices, 3, &indices, 3..9);
    };
    bench.context.target(Some(&view), None, [0.0, 0.0, 4.0, 4.0]);
    bench.context.clear(&view, [0.0; 4]);
    bench.context.use_program(&program);
    paint([1.0, 0.0, 0.0, 1.0], Some([1, 1, 3, 2]));
    paint([0.0, 0.0, 1.0, 1.0], Some([3, 3, 9, 9]));
    paint([0.0, 1.0, 0.0, 1.0], Some([2, 0, 2, 4]));
    let mut wanted = [CLEAR; 16];
    (wanted[5], wanted[6], wanted[15]) = (RED, RED, BLUE);
    assert_eq!(bench.pixels(&target), wanted);
    // Another target has no such part.
    bench.context.target(Some(&view), None, [0.0, 0.0, 4.0, 4.0]);
    bench.context.draw_part(&vertices, 3, &indices, 3..9);
    assert_ne!(bench.pixels(&target)[0], CLEAR);
    bench.context.draw_part(&vertices, 3, &indices, 3..10);
    assert!(bench.context.flush().is_err(), "more than there are");
}

#[test]
fn colours_lie_over_each_other() {
    let Some(bench) = Bench::new() else { return };
    let target = bench.image([2, 2]);
    let view = bench.view(&target, PLAIN);
    bench.context.target(Some(&view), None, [0.0, 0.0, 2.0, 2.0]);
    bench.context.clear(&view, [0.0, 0.0, 1.0, 1.0]);
    paint(&bench, &program(&bench, shader!(bench, "color_ps"), Blend::Over, Marks::Ignored), [0.5, 0.0, 0.0, 0.5]);
    let there = bench.pixels(&target)[0];
    assert!((127..=128).contains(&there[0]) && there[1] == 0 && (127..=128).contains(&there[2]) && there[3] == 255, "{there:?}");
}

#[test]
fn several_samples_become_one() {
    let Some(bench) = Bench::new() else { return };
    use vk::ImageUsageFlags as Usage;
    let request = ImageRequest { samples: 4, other_views: true, ..ImageRequest::new([4, 4], PLAIN, Usage::COLOR_ATTACHMENT | Usage::TRANSFER_SRC) };
    let (many, one) = (Image::new(&bench.device, &request).unwrap(), bench.image([4, 4]));
    let view = bench.view(&many, PLAIN);
    // A wall whose edge goes through the middle of the second column.
    let wall = bench.context.program(ProgramRequest {
        name: "wall",
        vertex: shader!(bench, "hidden_vs"),
        pixel: Some(shader!(bench, "color_ps")),
        blend: Blend::Replace,
        depth: None,
        marks: Marks::Ignored,
        vertices: Some(Vertices { stride: 8, parts: &[(vk::Format::R32G32_SFLOAT, 0)] }),
        strip: false,
    });
    let corners = [[0.0f32, 0.0], [0.375, 0.0], [0.0, 1.0], [0.0, 1.0], [0.375, 0.0], [0.375, 1.0]];
    let vertices = Buffer::with(&bench.device, &corners, vk::BufferUsageFlags::VERTEX_BUFFER).unwrap();
    bench.context.target(Some(&view), None, [0.0, 0.0, 4.0, 4.0]);
    bench.context.clear(&view, [0.0, 0.0, 0.0, 1.0]);
    bench.context.use_program(&wall);
    bench.context.constants(1, &Final { paint: [1.0; 4], ..Default::default() });
    bench.context.draw_vertices(&vertices, None, 6);
    bench.context.resolve(&many, &one);
    let there = bench.pixels(&one);
    assert_eq!((there[0][0], there[2][0]), (255, 0));
    assert!((100..=155).contains(&there[1][0]), "{:?}", there[1]);
}

#[test]
fn smaller_levels_are_made_in_linear_light() {
    let Some(bench) = Bench::new() else { return };
    use vk::ImageUsageFlags as Usage;
    let usage = Usage::SAMPLED | Usage::TRANSFER_SRC | Usage::TRANSFER_DST;
    let image = Image::new(&bench.device, &ImageRequest { mips: 3, layers: 2, ..ImageRequest::new([4, 4], GAMMA, usage) }).unwrap();
    for (layer, light) in [(0, 255), (1, 0)] {
        let pixels: Vec<u8> = (0..16).flat_map(|n| if (n + n / 4) % 2 == 0 { [light, light, light, 255] } else { [0, 0, 0, 255] }).collect();
        bench.context.upload(&image, Place::layer(layer), [4, 4], &pixels, 16);
    }
    bench.context.make_mips(&image);
    let level = |layer, mip| bench.context.read(&image, Place { layer, mip, at: [0, 0] }, [1, 1]).unwrap()[0];
    // Half of the light, which is more than half of the number.
    assert!((186..=190).contains(&level(0, 1)) && (186..=190).contains(&level(0, 2)), "{} {}", level(0, 1), level(0, 2));
    assert_eq!((level(0, 0), level(1, 2)), (255, 0));
}

/// Constants belong to the draw call they were set for, however many there are.
#[test]
fn a_thousand_draw_calls_keep_their_own_constants() {
    let Some(bench) = Bench::new() else { return };
    let target = bench.image([40, 40]);
    let (view, color) = (bench.view(&target, PLAIN), program(&bench, shader!(bench, "color_ps"), Blend::Replace, Marks::Ignored));
    for round in 0..3u32 {
        for n in 0..1600u32 {
            bench.context.target(Some(&view), None, [(n % 40) as f32, (n / 40) as f32, 1.0, 1.0]);
            let [low, high] = [(n % 256) as f32 / 255.0, (n / 256) as f32 / 255.0];
            paint(&bench, &color, [low, high, round as f32 / 255.0, 1.0]);
        }
        let there = bench.pixels(&target);
        for (n, pixel) in there.iter().enumerate() {
            assert_eq!(*pixel, [n as u8, (n >> 8) as u8, round as u8, 255]);
        }
    }
}

#[test]
fn work_has_numbers_and_takes_time() {
    let Some(bench) = Bench::new() else { return };
    let image = bench.image([256, 256]);
    let clock = Clock::new(&bench.device, 2).unwrap();
    let first = bench.context.flush().unwrap();
    assert_eq!(bench.context.flush().unwrap(), first, "nothing new was handed over");
    let mut last = first;
    for n in 0..50 {
        if let Some(clock) = &clock {
            bench.context.stamp(clock, 0);
        }
        bench.context.fill(&image, [n as f32 / 50.0; 4]);
        if let Some(clock) = &clock {
            bench.context.stamp(clock, 1);
        }
        let work = bench.context.flush().unwrap();
        assert_eq!(work, last + 1);
        assert!(bench.context.done() <= work);
        last = work;
    }
    assert!(!bench.context.wait(last + 1, Duration::ZERO).unwrap(), "nobody has begun that");
    assert!(bench.context.wait(last, Duration::from_secs(5)).unwrap());
    assert_eq!((bench.context.done(), bench.context.submitted()), (last, last));
    if let Some(clock) = &clock {
        let took = clock.between(0, 1).expect("both stamps are there");
        assert!(took > Duration::ZERO && took < Duration::from_secs(1), "{took:?}");
        assert_eq!(clock.between(0, 2), None);
        println!("{}: filling took {took:?}", bench.device.card().name);
    }
}

/// What is dropped while the card still uses it stays until that is done.
#[test]
fn things_may_be_dropped_at_once() {
    let Some(bench) = Bench::new() else { return };
    let target = bench.image([64, 64]);
    let view = bench.view(&target, PLAIN);
    for n in 0..20 {
        let area = [0.0, 0.0, 64.0, 64.0];
        let image = bench.image([64, 64]);
        bench.context.fill(&image, [n as f32 / 255.0, 0.0, 0.0, 1.0]);
        bench.context.target(Some(&view), None, area);
        let sampler = Sampler::new(&bench.device, SamplerRequest { across: Edge::Black, down: Edge::Same, anisotropy: 8 }).unwrap();
        bench.context.sampler(0, &sampler);
        show(&bench, &copying(&bench), Some(&bench.view(&image, PLAIN)), [64, 64], area);
        bench.context.reset();
        bench.context.flush().unwrap();
    }
    assert_eq!(bench.pixels(&target)[0], [19, 0, 0, 255]);
}

/// A library inside a program has only the program's device.
#[test]
fn a_device_of_a_program_can_copy() {
    let Some(bench) = Bench::new() else { return };
    let (theirs, device) = (bench.device.instance(), &bench.device);
    // SAFETY: everything belongs together, and `bench` lives longer.
    let borrowed = unsafe {
        let instance = Instance::of_program(theirs.entry().static_fn().get_instance_proc_addr, theirs.raw().handle(), theirs.version(), &[]);
        let queue = *device.queue();
        Device::of_program(instance, device.card().raw, device.raw().handle(), device.queue_family(), queue, &[]).unwrap()
    };
    assert_eq!(borrowed.card().number, device.card().number);
    let context = Context::new(&borrowed).unwrap();
    let mine = bench.image([4, 4]);
    bench.context.fill(&mine, [1.0, 0.0, 0.0, 1.0]);
    bench.context.finish().unwrap();
    // The image as the library sees it.
    // SAFETY: `mine` lives longer than what is done with it, and lies like that.
    let seen = unsafe { Image::of_somebody(&borrowed, mine.raw(), mine.request(), Use::CopyTo) };
    let copy = Image::new(&borrowed, mine.request()).unwrap();
    context.copy(&seen, Place::default(), &copy, Place::default(), [4, 4]);
    context.ready_for(&seen, Use::CopyTo);
    assert_eq!(context.read(&copy, Place::default(), [1, 1]).unwrap(), RED);
    // Drawing needs what the program's device may not have.
    let view = View::new(&copy, &ViewRequest::plain(&copy, PLAIN)).unwrap();
    context.target(Some(&view), None, [0.0, 0.0, 4.0, 4.0]);
    context.clear(&view, [0.0; 4]);
    assert!(context.flush().unwrap_err().to_string().contains("only copied"));
    assert_eq!(bench.pixels(&mine)[0], RED);
}

#[test]
fn cards_are_found_again_by_their_number() {
    let Some(bench) = Bench::new() else { return };
    let (instance, card) = (bench.device.instance(), bench.device.card());
    assert_eq!(instance.card(CardChoice::Number(card.number)).unwrap().name, card.name);
    let error = instance.card(CardChoice::Number(12345)).unwrap_err().to_string();
    assert!(error.contains(&card.name), "{error}");
    println!("{} ({}, Vulkan {}, {:?}), rank {:?}", card.name, card.driver, card.version_text(), card.kind, bench.device.rank());
    assert!([Rank::Realtime, Rank::High, Rank::Usual].contains(&bench.device.rank()));
}

#[test]
fn a_program_goes_on_with_a_target_of_another_kind() {
    let Some(bench) = Bench::new() else { return };
    let [plain, encoded] = [bench.image([4, 4]), bench.image([4, 4])];
    let color = program(&bench, shader!(bench, "color_ps"), Blend::Replace, Marks::Ignored);
    for (image, format) in [(&plain, PLAIN), (&encoded, GAMMA)] {
        bench.context.target(Some(&bench.view(image, format)), None, [0.0, 0.0, 4.0, 4.0]);
        paint(&bench, &color, [0.5, 0.0, 0.0, 1.0]);
    }
    assert_eq!(color.ready_for().len(), 2, "each needs one of its own");
    let (plain, encoded) = (bench.pixels(&plain)[0][0], bench.pixels(&encoded)[0][0]);
    assert!((127..=128).contains(&plain) && (187..=189).contains(&encoded), "{plain} {encoded}");
}

/// Compiling takes long, so it can be done before.
#[test]
fn programs_can_be_prepared_from_another_thread() {
    let Some(bench) = Bench::new() else { return };
    let program = copying(&bench);
    let kind = TargetKind { color: Some(PLAIN), depth: None, samples: 1 };
    std::thread::scope(|scope| scope.spawn(|| program.prepare(kind)).join()).unwrap().unwrap();
    let start = Instant::now();
    program.prepare(kind).unwrap();
    assert!(start.elapsed() < Duration::from_millis(5), "it was compiled again");
}

/// The other tests rely on it.
#[test]
fn the_validation_layer_is_heard() {
    let Some(bench) = Bench::new() else { return };
    let instance = bench.device.instance();
    if instance.complaints().is_none() {
        return println!("skipped: it isn't installed");
    }
    // A flag that doesn't exist harms nobody.
    let wrong = vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::from_raw(1 << 9));
    // SAFETY: the fence is destroyed at once.
    unsafe {
        let fence = bench.device.raw().create_fence(&wrong, None).unwrap();
        bench.device.raw().destroy_fence(fence, None);
    }
    assert_eq!(instance.complaints().map(|complaints| complaints.len()), Some(1));
}
