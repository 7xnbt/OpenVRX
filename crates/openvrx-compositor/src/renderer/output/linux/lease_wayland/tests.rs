//! A made-up desktop that lends displays, at the other end of a real connection.

use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

use openvrx_vulkan::DeviceFile;
use wayland_backend::protocol::{Argument, Message};
use wayland_backend::rs::server::{Backend, ClientData, ClientId, GlobalHandler, GlobalId, Handle, ObjectData, ObjectId};

use super::super::locked;
use super::*;

/// Files of the kernel that stand for graphics cards and for a lease.
const CARDS: [&str; 2] = ["/dev/null", "/dev/zero"];
const LEASE: &str = "/dev/full";

/// What the desktop has, and what it does when it is asked.
#[derive(Clone, Default)]
struct Plan {
    /// Displays of each card: name, number, and whether it is gone again at once.
    cards: Vec<Vec<(&'static str, Option<u32>, bool)>>,
    refuses: bool,
}

/// What a test tells the desktop to do.
enum Order {
    TakeBack,
    Leave,
}

/// What the desktop tells the test.
#[derive(Debug, PartialEq)]
enum News {
    /// Somebody wants the display of this name at the card with this index.
    Asked(usize, String),
    GivenBack,
}

struct Desktop {
    plan: Plan,
    /// The displays that were listed.
    listed: Vec<(ObjectId, usize, String)>,
    lease: Option<ObjectId>,
    tell: Sender<News>,
}

fn send(handle: &Handle, sender: &ObjectId, opcode: u16, argument: Option<Argument<ObjectId, RawFd>>) {
    let message = Message { sender_id: sender.clone(), opcode, args: argument.into_iter().collect() };
    handle.send_event(message).expect("the object is there");
}

fn send_file(handle: &Handle, sender: &ObjectId, opcode: u16, path: &str) {
    let file = File::open(path).expect("a file of the kernel");
    // A copy of it goes with the message.
    send(handle, sender, opcode, Some(Argument::Fd(file.as_raw_fd())));
}

/// One card of the desktop.
struct Card(usize);

impl GlobalHandler<Desktop> for Card {
    fn bind(
        self: Arc<Self>,
        handle: &Handle,
        desktop: &mut Desktop,
        client: ClientId,
        _: GlobalId,
        device: ObjectId,
    ) -> Arc<dyn ObjectData<Desktop>> {
        send_file(handle, &device, 0, CARDS[self.0]);
        for (name, number, is_gone) in desktop.plan.cards[self.0].clone() {
            let connector = handle.create_object(client.clone(), WpDrmLeaseConnectorV1::interface(), 1, Arc::new(Thing)).expect("a client");
            send(handle, &device, 1, Some(Argument::NewId(connector.clone())));
            send(handle, &connector, 0, Some(Argument::Str(Some(Box::new(CString::new(name).expect("a name"))))));
            if let Some(number) = number {
                send(handle, &connector, 2, Some(Argument::Uint(number)));
            }
            send(handle, &connector, 3, None);
            if is_gone {
                send(handle, &connector, 4, None);
            }
            desktop.listed.push((connector, self.0, name.to_owned()));
        }
        send(handle, &device, 2, None);
        Arc::new(Thing)
    }
}

/// Any object of the protocol; its interface says what it is.
struct Thing;

impl ObjectData<Desktop> for Thing {
    fn request(
        self: Arc<Self>,
        handle: &Handle,
        desktop: &mut Desktop,
        _: ClientId,
        message: Message<ObjectId, OwnedFd>,
    ) -> Option<Arc<dyn ObjectData<Desktop>>> {
        match (message.sender_id.interface().name, message.opcode, message.args.first()) {
            ("wp_drm_lease_device_v1", 1, _) => send(handle, &message.sender_id, 3, None),
            ("wp_drm_lease_request_v1", 0, Some(Argument::Object(connector))) => {
                let (_, card, name) = desktop.listed.iter().find(|(id, ..)| id == connector).expect("one of those it listed");
                let _ = desktop.tell.send(News::Asked(*card, name.clone()));
            }
            ("wp_drm_lease_request_v1", 1, Some(Argument::NewId(lease))) => {
                if desktop.plan.refuses {
                    send(handle, lease, 1, None);
                } else {
                    send_file(handle, lease, 0, LEASE);
                }
                desktop.lease = Some(lease.clone());
            }
            _ => {}
        }
        message.args.iter().any(|argument| matches!(argument, Argument::NewId(_))).then(|| Arc::new(Thing) as _)
    }

    fn destroyed(self: Arc<Self>, _: &Handle, desktop: &mut Desktop, _: ClientId, object: ObjectId) {
        if desktop.lease.take_if(|lease| *lease == object).is_some() {
            let _ = desktop.tell.send(News::GivenBack);
        }
    }
}

struct Anybody;

impl ClientData for Anybody {}

/// Start a desktop, and connect to it.
fn desktop(plan: Plan) -> (Result<Connection, String>, Sender<Order>, Receiver<News>) {
    let (ours, its) = UnixStream::pair().expect("two ends");
    let (order, orders) = channel();
    let (tell, news) = channel();
    std::thread::spawn(move || {
        let mut backend = Backend::<Desktop>::new().expect("a desktop");
        let mut handle = backend.handle();
        for card in 0..plan.cards.len() {
            handle.create_global(WpDrmLeaseDeviceV1::interface(), 1, Arc::new(Card(card)));
        }
        handle.insert_client(its, Arc::new(Anybody)).expect("a client");
        let mut desktop = Desktop { plan, listed: Vec::new(), lease: None, tell };
        loop {
            backend.dispatch_all_clients(&mut desktop).expect("it goes on");
            match orders.try_recv() {
                Ok(Order::TakeBack) => send(&handle, desktop.lease.as_ref().expect("it was lent"), 1, None),
                Ok(Order::Leave) => return,
                // The test is over.
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            // A client that has gone gets nothing more.
            let _ = backend.flush(None);
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    (Connection::from_socket(ours).map_err(|error| error.to_string()), order, news)
}

const LONGEST: Duration = Duration::from_secs(10);

/// The kernel's file for one of [`CARDS`].
fn card(index: usize) -> Option<DeviceFile> {
    device_file(&File::open(CARDS[index]).expect("a file of the kernel"))
}

fn place(name: &str, id: u32, at: usize) -> Place {
    Place { name: name.into(), id: Some(id), card: card(at) }
}

fn two_cards() -> Plan {
    Plan { cards: vec![vec![("DP-1", Some(77), false)], vec![("DP-1", Some(77), false), ("DP-2", Some(80), false)]], refuses: false }
}

type Asked = (Result<Option<Borrowed>, Refused>, Lends, Sender<Order>, Receiver<News>);

fn borrow_from(plan: Plan, place: Option<&Place>) -> Asked {
    let (connection, order, news) = desktop(plan);
    let mut lends = Lends::Unasked;
    let borrowed = borrow(connection, "Test Headset", place, &mut lends);
    (borrowed, lends, order, news)
}

fn when_lost(borrowed: &Borrowed) -> String {
    let start = Instant::now();
    loop {
        if let Some(why) = locked(&*borrowed.lease).lost() {
            return why;
        }
        assert!(start.elapsed() < LONGEST, "nobody hears that it is over");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn the_headsets_display_is_lent_and_given_back() {
    let (borrowed, _, _order, news) = borrow_from(two_cards(), Some(&place("DP-1", 77, 1)));
    let borrowed = borrowed.expect("nothing is refused").expect("it is lent");
    assert_eq!((borrowed.connector, borrowed.name.as_str()), (77, "DP-1"));
    assert_eq!(device_file(&borrowed.file), device_file(&File::open(LEASE).expect("a file of the kernel")));
    assert_eq!(news.recv_timeout(LONGEST), Ok(News::Asked(1, "DP-1".into())), "both cards have such a connector");
    assert_eq!(locked(&*borrowed.lease).lost(), None);
    drop(borrowed);
    assert_eq!(news.recv_timeout(LONGEST), Ok(News::GivenBack));
}

#[test]
fn a_lease_that_ends_is_noticed() {
    let (borrowed, _, order, _news) = borrow_from(two_cards(), Some(&place("DP-2", 80, 1)));
    let borrowed = borrowed.expect("nothing is refused").expect("it is lent");
    order.send(Order::TakeBack).expect("the desktop runs");
    assert_eq!(when_lost(&borrowed), "the desktop has taken it back");

    let (borrowed, _, order, _news) = borrow_from(two_cards(), Some(&place("DP-2", 80, 1)));
    let borrowed = borrowed.expect("nothing is refused").expect("it is lent");
    order.send(Order::Leave).expect("the desktop runs");
    assert!(when_lost(&borrowed).contains("the desktop has gone"));
}

#[test]
fn a_desktop_that_refuses_is_named_as_the_reason() {
    let (borrowed, _, _order, _news) = borrow_from(Plan { refuses: true, ..two_cards() }, Some(&place("DP-2", 80, 1)));
    let refused = borrowed.err().expect("it is refused");
    assert!(refused.retry && refused.problem.contains("Another program may have it"), "{refused:?}");
    // One that doesn't say where the display is can't be used either.
    let unknown = Plan { cards: vec![vec![("DP-2", None, false)]], refuses: false };
    let (borrowed, _, _order, _news) = borrow_from(unknown, Some(&place("DP-2", 80, 0)));
    assert!(borrowed.err().expect("it is refused").problem.contains("Update the desktop"));
}

#[test]
fn a_desktop_without_the_headsets_display_says_what_it_has() {
    let its_place = place("DP-2", 80, 0);
    let lends = |cards: Vec<Vec<_>>| {
        let (borrowed, lends, _order, _news) = borrow_from(Plan { cards, refuses: false }, Some(&its_place));
        assert!(matches!(borrowed, Ok(None)));
        lends
    };
    assert_eq!(lends(vec![]), Lends::Never);
    assert_eq!(lends(vec![vec![]]), Lends::Nothing);
    assert_eq!(lends(vec![vec![("DP-2", Some(80), true)]]), Lends::Nothing, "it was unplugged meanwhile");
    assert_eq!(lends(vec![vec![("DP-1", Some(77), false)]]), Lends::Others);
    let mut found = Lends::Unasked;
    assert!(matches!(borrow(Err("no socket".into()), "Test Headset", None, &mut found), Ok(None)));
    assert_eq!(found, Lends::Unreachable("Wayland: no socket".into()));
}

#[test]
fn the_offers_are_listed_with_their_cards() {
    let (connection, _order, _news) = desktop(two_cards());
    let (lends, offers) = offers(connection);
    assert_eq!((lends, offers.len()), (Lends::Others, 3));
    let last = offers.iter().find(|offer| offer.name == "DP-2").expect("it is listed");
    assert_eq!((last.id, last.card), (Some(80), card(1)));
    assert_ne!(card(0), card(1));
}
