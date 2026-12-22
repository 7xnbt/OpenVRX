//! Programs that use their context on several threads, or make a new one.

use openvrx_client::graphics::opengl::{OpenGl, Sharing};
use openvrx_client::graphics::{GraphicsDevice, Source};
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_core::display::PixelRect;
use openvrx_ipc::formats;
use openvrx_ipc::session::SwapchainRequest;

use super::context::{current, make_none_current, GlContext};
use super::{on_card, Game, NEWEST, OLDEST};
use crate::checks::{Program, Shape, Target};
use crate::pixels::{self, shade};
use crate::stage::{Stage, PATIENCE};

/// A program may have its context current on the thread that calls, or
/// nowhere, and has the same afterwards.
#[test]
fn the_context_may_be_current_here_or_nowhere() {
    on_card("opengl.threads", OLDEST, false, |stage, game| {
        let graphics = &game.graphics;
        let mine = current();
        let (format, shape) = (formats::RGBA8, Shape { width: 64, height: 48, slices: 1, samples: 1, format: formats::RGBA8 });
        let own = game.own_texture(&shape).expect("a texture");
        let source = Source { texture: own.texture, slice: 0 };
        let whole = PixelRect { x: 0, y: 0, width: 64, height: 48 };
        make_none_current();
        assert!(OpenGl::current().is_err_and(|error| error.to_string().contains("no context is current")));
        assert!(!graphics.library.is_current());
        graphics.import_fence(stage.take_fence()).expect("the fence opens");

        // Frames in three situations.  `Watched` looks whether the same
        // context as before is current after each call.
        let other = GlContext::new(OLDEST).expect("another context");
        assert_ne!(current(), mine);
        let frame = |what: &str| {
            let open = stage.swapchain(graphics, SwapchainRequest { images: 1, ..SwapchainRequest::new(64, 48, 1, format) });
            unsafe { graphics.copy(&source, whole, open.chain.images.native()[0], 0) }.unwrap_or_else(|error| panic!("{what}: {error}"));
            stage.reader.wait(stage.session.signal(graphics).expect("the fence is signalled"));
            let picture = stage.reader.read(&open.textures[0], 0, 0);
            for (wanted, [x, y, ..]) in shape.quarters(0) {
                assert!(pixels::is(format, picture.pixel(x, y), wanted), "{what}: pixel {x},{y}");
            }
            open
        };
        let first = frame("another context is current");
        make_none_current();
        let second = frame("no context is current");
        game.context.make_current();
        assert!(graphics.library.is_current());
        let third = frame("the program's context is current");
        let names: Vec<u32> = [&first, &second, &third].map(|open| open.chain.images.native()[0] as u32).to_vec();

        // On another thread than the one that has the context, calls fail
        // and say why; what is dropped there is deleted later.
        std::thread::scope(|scope| {
            let elsewhere = scope.spawn(|| {
                let error = graphics.library.signal(1000).expect_err("the context is in use").to_string();
                assert!(error.contains("current on this thread, or on none"), "{error}");
                drop(first.chain);
                assert_eq!(current(), 0);
            });
            elsewhere.join().expect("nothing unexpected");
        });
        let there = |name: u32| unsafe { (game.gl.is_texture)(name) } != 0;
        assert_eq!(names.iter().map(|name| there(*name)).collect::<Vec<_>>(), [true; 3]);
        graphics.unchanged("dropping a swapchain", || drop(second.chain));
        assert_eq!(names.iter().map(|name| there(*name)).collect::<Vec<_>>(), [false, false, true], "both are gone now");
        assert_eq!(current(), mine);

        // Once nobody has the context, another thread may call.
        make_none_current();
        let session = &stage.session;
        std::thread::scope(|scope| {
            let elsewhere = scope.spawn(|| {
                let value = session.signal(graphics).expect("the fence is signalled");
                drop(third.chain);
                assert_eq!(current(), 0);
                value
            });
            stage.reader.wait(elsewhere.join().expect("nothing unexpected"));
        });
        game.context.make_current();
        assert!(!there(names[2]));
        assert_eq!(other.messages(), Vec::<String>::new());
        drop(other);
        game.context.make_current();
        assert_eq!(game.complaints(), Vec::<String>::new());
    });
}

/// Two threads may open and close swapchains at the same time when neither
/// has the context.
#[test]
fn calls_on_two_threads_take_turns() {
    on_card("opengl.turns", NEWEST, false, |stage, game| {
        let graphics = &game.graphics.library;
        graphics.import_fence(stage.take_fence()).expect("the fence opens");
        // Somebody has to have drawn something.
        let shape = Shape { width: 16, height: 16, slices: 1, samples: 1, format: formats::RGBA8 };
        drop(game.own_texture(&shape));
        make_none_current();
        let session = &stage.session;
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    for _ in 0..20 {
                        let open = session.open_swapchain(graphics, SwapchainRequest::new(32, 32, 2, formats::RGBA8)).expect("a swapchain");
                        assert!(open.swapchain.next_image(PATIENCE).is_ok());
                        session.signal(graphics).expect("the fence is signalled");
                    }
                });
            }
        });
        game.context.make_current();
        assert_eq!(game.complaints(), Vec::<String>::new());
    });
}

/// Some programs throw their context away and make another one, when the
/// player changes the resolution for instance.  Names begin at 1 again in
/// there, so what is left of the old one must not be looked for in it.
#[test]
fn a_new_context_is_not_taken_for_the_old_one() {
    const FORMAT: u32 = formats::RGBA8;
    let request = SwapchainRequest { images: 1, ..SwapchainRequest::new(32, 32, 1, FORMAT) };
    for sharing in [Sharing::MemoryObjects, Sharing::Interop] {
        println!("{sharing:?}");
        let stage = Stage::open(&format!("opengl.again.{sharing:?}"), AdapterChoice::First);
        let Some(Game { graphics, context, .. }) = Game::new(&stage, OLDEST, sharing, false) else { continue };
        let (library, fence) = (graphics.library, stage.take_fence());
        library.import_fence(fence.try_clone().expect("a second handle")).expect("the fence opens");
        let old = stage.swapchain(&library, request);
        drop(context);
        assert!(!library.is_current());
        let error = library.signal(1000).expect_err("the context is gone").to_string();
        assert!(error.contains("can't be used here"), "{error}");

        let game = Game::new(&stage, OLDEST, sharing, false).expect("the same as before");
        assert!(!library.is_current(), "this is another one");
        game.graphics.import_fence(fence).expect("the fence opens again");
        let new = stage.swapchain(&game.graphics, request);
        let image = new.chain.images.native()[0];
        println!("names: {:?} in the old context, {image} in the new one", old.chain.images.native());
        game.graphics.unchanged("dropping what belonged to the old context", || drop((old.chain, library)));

        let chain = &new.chain;
        assert_eq!((chain.acquire(), chain.wait(PATIENCE)), (Ok(Some(0)), Ok(Some(0))));
        game.clear(Target { image, format: FORMAT, width: 32, height: 32, mip: 0, slice: 0 }, shade(FORMAT, 1));
        assert_eq!(chain.release(), Ok(Some(0)));
        stage.reader.wait(stage.session.signal(&game.graphics).expect("the fence is signalled"));
        assert!(pixels::is(FORMAT, stage.reader.read(&new.textures[0], 0, 0).pixel(5, 5), shade(FORMAT, 1)));
        assert_eq!(game.complaints(), Vec::<String>::new());
    }
}
