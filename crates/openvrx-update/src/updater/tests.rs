//! Checks with a made-up GitHub, and the whole way with a server on this PC.

use super::*;
use crate::address::Hosts;
use crate::client::fake::{Page, Pages};
use crate::store::tests::Temp;

const NEWEST: &str = "https://api.github.com/repos/7xnbt/OpenVRX/releases/latest";
const FILE: &str = "https://github.com/7xnbt/OpenVRX/releases/download/setup.exe";

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

/// GitHub's answer about a version whose installer is at `address`.
fn release(version: &str, address: &str, bytes: &[u8]) -> String {
    let (sum, size) = crate::Sha256::of(bytes).unwrap();
    let digest = format!("sha256:{}", crate::sha256::write(&sum));
    let installer =
        serde_json::json!({ "name": format!("openvrx-{version}-setup.exe"), "size": size, "browser_download_url": address, "digest": digest });
    serde_json::json!({ "tag_name": format!("v{version}"), "assets": [installer] }).to_string()
}

/// This program, 0.1.3, in a folder of its own.
fn program(temp: &Temp) -> Program {
    let folder = temp.0.join("program");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("openvrx.exe");
    std::fs::write(&file, "0.1.3").unwrap();
    Program { version: version("0.1.3"), is_unfinished: false, file, since: SystemTime::now() }
}

fn updates(temp: &Temp) -> PathBuf {
    temp.0.join("updates")
}

fn asking(pages: Pages, temp: &Temp) -> Updater {
    let source = Source { client: Box::new(pages), newest: Address::parse(NEWEST, Hosts::GitHub) };
    Updater::with(source, program(temp), updates(temp), false, || {})
}

/// Wait until something is so, and return it.
fn when(updater: &Updater, is_so: impl Fn(&View) -> bool) -> View {
    let since = Instant::now();
    loop {
        let view = updater.view();
        if is_so(&view) {
            return view;
        }
        assert!(since.elapsed() < Duration::from_secs(30), "{view:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn is_done(view: &View) -> bool {
    !matches!(view.activity, Activity::Checking | Activity::Downloading { .. } | Activity::Starting)
}

fn check(updater: &Updater) -> View {
    updater.check();
    when(updater, is_done)
}

#[test]
fn a_newer_version_is_found_and_known_at_the_next_start() {
    let temp = Temp::new("found");
    let updater = asking(Pages::with([(NEWEST, Page::of(release("0.1.10", FILE, b"12345")))]), &temp);
    assert_eq!(updater.view(), View::default());
    let view = check(&updater);
    let newer = Newer { version: version("0.1.10"), size: 5 };
    assert_eq!((view.newer, view.activity), (Some(newer), Activity::Nothing));
    let checked = view.checked.unwrap();
    assert!(checked.elapsed().unwrap() < Duration::from_secs(30));

    drop(updater);
    let view = asking(Pages::default(), &temp).view();
    assert_eq!((view.newer, view.activity), (Some(newer), Activity::Nothing), "before anybody is asked");
    let difference = checked.duration_since(view.checked.unwrap()).unwrap();
    assert!(difference < Duration::from_secs(1), "{difference:?}");
}

#[test]
fn the_same_or_an_older_version_isnt_offered() {
    for published in ["0.1.3", "0.1.2", "0.0.9"] {
        let temp = Temp::new("older");
        let updater = asking(Pages::with([(NEWEST, Page::of(release(published, FILE, b"12345")))]), &temp);
        let view = check(&updater);
        assert_eq!((view.newer, view.activity), (None, Activity::Nothing), "{published}");
        assert!(view.checked.is_some());
        drop(updater);
        assert_eq!(asking(Pages::default(), &temp).view().newer, None, "{published}, at the next start");
    }
}

/// Whoever tries out a build of 0.1.4 gets 0.1.4 when it is finished.
#[test]
fn a_build_for_trying_out_is_older_than_its_finished_version() {
    let pages = || Pages::with([(NEWEST, Page::of(release("0.1.4", FILE, b"12345"))), (FILE, Page::of("12345"))]);
    for (is_unfinished, activity) in [(true, Activity::Ready), (false, Activity::Nothing)] {
        let temp = Temp::new("trying out");
        let start = || {
            let source = Source { client: Box::new(pages()), newest: Address::parse(NEWEST, Hosts::GitHub) };
            Updater::with(source, Program { version: version("0.1.4"), is_unfinished, ..program(&temp) }, updates(&temp), false, || {})
        };
        let updater = start();
        assert_eq!(check(&updater).newer.is_some(), is_unfinished);
        assert_eq!(start().view().newer.is_some(), is_unfinished, "at the next start");
        updater.update();
        assert_eq!(when(&updater, is_done).activity, activity);
    }
}

#[test]
fn an_update_that_was_installed_is_no_news_any_more() {
    let temp = Temp::new("installed");
    let last = Last { checked: SystemTime::now(), newest: Newer { version: version("0.1.3"), size: 5 } };
    last.write(&updates(&temp)).unwrap();
    let view = asking(Pages::default(), &temp).view();
    assert!(view.newer.is_none() && view.checked.is_some(), "{view:?}");
}

#[test]
fn a_question_without_an_answer_changes_nothing_that_is_known() {
    let temp = Temp::new("unanswered");
    let newer = Newer { version: version("0.1.4"), size: 5 };
    let checked = SystemTime::now() - Duration::from_secs(86_400);
    Last { checked, newest: newer }.write(&updates(&temp)).unwrap();
    let view = check(&asking(Pages::default(), &temp));
    assert_eq!((view.newer, view.activity), (Some(newer), Activity::CheckFailed(Problem::Unreachable)));
    assert!(view.checked.unwrap().elapsed().unwrap() > Duration::from_secs(86_000));
    assert_eq!(Last::read(&updates(&temp)).unwrap().newest, newer);
}

#[test]
fn an_address_that_isnt_this_pcs_is_an_error_and_github_isnt_asked_instead() {
    let temp = Temp::new("variable");
    let newest = Address::of_newest(Some("http://192.0.2.1/latest"));
    let updater = Updater::with(Source { client: Box::new(Pages::default()), newest }, program(&temp), updates(&temp), false, || {});
    assert_eq!(check(&updater).activity, Activity::CheckFailed(Problem::Elsewhere("http://192.0.2.1/latest".into())));
}

#[test]
fn it_asks_by_itself_only_if_it_is_to() {
    let temp = Temp::new("automatic");
    let source = || Source { client: Box::new(Pages::with([(NEWEST, Page::of(release("0.1.4", FILE, b"1")))])), newest: Address::parse(NEWEST, Hosts::GitHub) };
    let started_before = || Program { since: SystemTime::now() - Duration::from_secs(60), ..program(&temp) };
    let updater = Updater::with(source(), started_before(), updates(&temp), false, || {});
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(updater.view(), View::default());
    updater.set_automatic(true);
    when(&updater, |view| view.newer.is_some());
    drop(updater);

    std::fs::remove_dir_all(updates(&temp)).unwrap();
    let updater = Updater::with(source(), started_before(), updates(&temp), true, || {});
    when(&updater, |view| view.newer.is_some());
}

#[test]
fn a_check_that_comes_by_itself_leaves_the_reason_of_a_failed_update() {
    let temp = Temp::new("reason");
    let source = Source { client: Box::new(Pages::with([(NEWEST, Page::of(release("0.1.4", FILE, b"1")))])), newest: Address::parse(NEWEST, Hosts::GitHub) };
    let started_before = Program { since: SystemTime::now() - Duration::from_secs(60), ..program(&temp) };
    let updater = Updater::with(source, started_before, updates(&temp), false, || {});
    updater.failed("OpenVRX didn't close.".into());
    updater.set_automatic(true);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(updater.view().activity, Activity::UpdateFailed(Problem::Other("OpenVRX didn't close.".into())));
    // One that the user wants does ask.
    assert!(check(&updater).newer.is_some());
    assert_eq!(updater.view().activity, Activity::Nothing);
}

#[test]
fn it_is_time_shortly_after_the_start_and_then_twice_a_day() {
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_000_000);
    let after = |seconds| start + Duration::from_secs(seconds);
    let left = |asked, checked, now| time_left(asked, checked, start, now).as_secs();
    assert_eq!((left(None, None, start), left(None, None, after(8))), (8, 0));
    // The last answer is from yesterday, or a minute old.
    assert_eq!(left(None, Some(start - Duration::from_secs(86_400)), after(8)), 0);
    assert_eq!(left(None, Some(start - Duration::from_secs(60)), after(8)), 532);

    let hour = 3600;
    let answered = Some((after(10), true));
    assert_eq!((left(answered, None, after(10)), left(answered, None, after(10 + 12 * hour))), (12 * hour, 0));
    // The PC slept over it.
    assert_eq!(left(answered, None, after(100 * hour)), 0);
    let unanswered = Some((after(10), false));
    assert_eq!((left(unanswered, None, after(20)), left(unanswered, None, after(10 + hour))), (hour - 10, 0));
    // The clock was wrong before.
    assert_eq!(left(answered, None, start - Duration::from_secs(1000)), 0);
}

#[test]
fn an_installer_is_downloaded_with_one_click() {
    let temp = Temp::new("click");
    let bytes = vec![7; 150_000];
    let updater = asking(Pages::with([(NEWEST, Page::of(release("0.1.4", FILE, &bytes))), (FILE, Page::of(bytes.clone()))]), &temp);
    updater.update();
    assert!(updater.view().activity.is_update(), "it shows at once");
    let view = when(&updater, is_done);
    assert_eq!(view.activity, Activity::Ready);
    assert_eq!(view.newer.map(|newer| newer.version), Some(version("0.1.4")), "it wasn't known before");
    assert_eq!(std::fs::read(updates(&temp).join("openvrx-0.1.4-setup.exe")).unwrap(), bytes);
    assert_eq!(std::fs::read_to_string(temp.0.join("program/openvrx.exe")).unwrap(), "0.1.3", "the program is as it was");

    // While it is ready, nothing else begins.
    updater.check();
    updater.update();
    assert_eq!(updater.view().activity, Activity::Ready);
    updater.cancel();
    assert_eq!(updater.view().activity, Activity::Nothing);
}

#[test]
fn a_release_that_was_taken_back_isnt_installed() {
    let temp = Temp::new("taken back");
    let newest = Newer { version: version("0.1.4"), size: 5 };
    Last { checked: SystemTime::now(), newest }.write(&updates(&temp)).unwrap();
    let updater = asking(Pages::with([(NEWEST, Page::of(release("0.1.3", FILE, b"12345")))]), &temp);
    assert!(updater.view().newer.is_some());
    updater.update();
    let view = when(&updater, is_done);
    assert_eq!((view.newer, view.activity), (None, Activity::Nothing));
}

#[test]
fn a_failed_update_says_why_and_can_be_tried_again() {
    let temp = Temp::new("failed");
    let pages = Pages::with([(NEWEST, Page::of(release("0.1.4", FILE, b"12345"))), (FILE, Page::of("54321"))]);
    let updater = asking(pages, &temp);
    for _ in 0..2 {
        updater.update();
        let view = when(&updater, is_done);
        assert_eq!(view.activity, Activity::UpdateFailed(Problem::WrongFile));
        assert!(view.newer.is_some(), "it is still offered");
    }
}

/// Before anything is downloaded, and before GitHub is even asked.
#[cfg(windows)]
#[test]
fn a_program_that_cant_be_replaced_isnt_updated() {
    let temp = Temp::new("rights");
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("notepad.exe");
    let pages = Pages::with([(NEWEST, Page::of(release("0.1.4", FILE, b"12345")))]);
    let source = Source { client: Box::new(pages), newest: Address::parse(NEWEST, Hosts::GitHub) };
    let updater = Updater::with(source, Program { file: system, ..program(&temp) }, updates(&temp), false, || {});
    updater.update();
    let view = when(&updater, is_done);
    assert!(matches!(view.activity, Activity::UpdateFailed(Problem::NoRights(_))), "{view:?}");
    assert!(view.newer.is_none() && !updates(&temp).exists());
}

#[test]
fn what_is_left_of_the_last_update_is_deleted_after_a_while() {
    let temp = Temp::new("left");
    let folder = updates(&temp);
    std::fs::create_dir_all(&folder).unwrap();
    let program = Program { since: SystemTime::now() - Duration::from_secs(60), ..program(&temp) };
    let left = [folder.join("openvrx-0.1.3-setup.exe"), program.file.with_file_name("openvrx.exe.replaced-0")];
    let part = folder.join("openvrx-0.1.3-setup.exe.2.part");
    for file in left.iter().chain([&part]) {
        std::fs::write(file, "x").unwrap();
    }
    // The note is there until the app has read it.
    let note = folder.join("result.json");
    std::fs::write(&note, "{}").unwrap();
    let start = |program| {
        Updater::with(Source { client: Box::new(Pages::default()), newest: Address::parse(NEWEST, Hosts::GitHub) }, program, folder.clone(), false, || {})
    };
    let updater = start(Program { file: program.file.clone(), ..program });
    std::thread::sleep(Duration::from_millis(100));
    assert!(left.iter().all(|file| file.exists()) && !part.exists());
    drop(updater);
    std::fs::remove_file(note).unwrap();
    let _updater = start(program);
    let since = Instant::now();
    while left.iter().any(|file| file.exists()) {
        assert!(since.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// With Windows' HTTP and a server on this PC.
#[cfg(windows)]
mod over_http {
    use super::*;
    use crate::handover::tests::{shell, LINGERS};
    use crate::server::{Reply, Server};
    use crate::winhttp::WinHttp;

    fn asking(server: &Server, temp: &Temp, changed: impl Fn() + Send + Sync + 'static) -> Updater {
        let newest = Address::of_newest(Some(&server.address("/latest")));
        Updater::with(Source { client: Box::new(WinHttp), newest }, program(temp), updates(temp), false, changed)
    }

    /// A server with a version whose installer has `bytes`.
    fn publishing(bytes: &[u8], reply: Reply) -> Server {
        let server = Server::start([("/start", Reply::to("/setup.exe")), ("/setup.exe", reply)]);
        server.answer("/latest", Reply::of(release("0.1.4", &server.address("/start"), bytes)));
        server
    }

    /// Ask for an update by a stand-in for the installer, which `does`
    /// something.
    fn request(temp: &Temp, does: &str) -> Request {
        Request {
            program: temp.0.join("program/openvrx.exe"),
            wait_for: std::process::id(),
            log: updates(temp).join("update.log"),
            result: temp.0.join("result.json"),
            start_with: vec![format!("/c {does}")],
        }
    }

    #[test]
    fn the_whole_way_from_the_question_to_the_running_installer() {
        let temp = Temp::new("whole way");
        let bytes = shell();
        let server = publishing(&bytes, Reply::of(bytes.clone()));
        let changes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&changes);
        let updater = asking(&server, &temp, move || _ = seen.fetch_add(1, Ordering::SeqCst));
        assert_eq!(check(&updater).newer, Some(Newer { version: version("0.1.4"), size: bytes.len() as u64 }));
        updater.update();
        assert_eq!(when(&updater, is_done).activity, Activity::Ready);
        assert_eq!(std::fs::read(updates(&temp).join("openvrx-0.1.4-setup.exe")).unwrap(), bytes);
        assert!(changes.load(Ordering::SeqCst) >= 3, "the app was told");

        updater.install(request(&temp, &format!("echo it runs>>update.log& {LINGERS}")));
        assert_eq!(when(&updater, is_done).activity, Activity::Started);
        assert_eq!(std::fs::read_to_string(updates(&temp).join("update.log")).unwrap(), "it runs\r\n");
        // Nobody can put another file in its place while OpenVRX closes.
        let (installer, aside) = (updates(&temp).join("openvrx-0.1.4-setup.exe"), updates(&temp).join("aside.exe"));
        assert!(std::fs::rename(&installer, &aside).is_err());

        updater.failed("OpenVRX didn't close.".into());
        let view = updater.view();
        assert_eq!(view.activity, Activity::UpdateFailed(Problem::Other("OpenVRX didn't close.".into())));
        std::fs::rename(&installer, &aside).unwrap();
        // It ends by itself: only then its folder can go.
        place::patiently(Duration::from_secs(20), || std::fs::remove_file(&aside)).unwrap();
    }

    #[test]
    fn an_installer_that_ends_right_away_is_an_update_that_failed() {
        let temp = Temp::new("failed start");
        let bytes = shell();
        let server = publishing(&bytes, Reply::of(bytes.clone()));
        let updater = asking(&server, &temp, || {});
        // It is good for another try.
        for _ in 0..2 {
            updater.update();
            assert_eq!(when(&updater, is_done).activity, Activity::Ready);
            updater.install(request(&temp, "exit 3"));
            assert!(updater.view().activity.is_update(), "it shows at once");
            let view = when(&updater, is_done);
            assert!(matches!(&view.activity, Activity::UpdateFailed(Problem::NotStarted(why)) if why.starts_with("it ended right away")), "{view:?}");
            assert!(view.newer.is_some());
        }
    }

    #[test]
    fn a_download_that_goes_wrong_leaves_nothing_behind() {
        let bytes = vec![5; 300_000];
        let mut other = bytes.clone();
        other[299_999] = 6;
        for (name, reply) in [
            ("sum", Reply::of(other)),
            ("size", Reply::of(vec![5; 299_999])),
            ("cut", Reply { cut_off_after: Some(200_000), ..Reply::of(bytes.clone()) }),
            ("gone", Reply { status: 404, ..Reply::of("") }),
            ("away", Reply::to("http://192.0.2.1/setup.exe")),
        ] {
            let temp = Temp::new(name);
            let server = publishing(&bytes, reply);
            let updater = asking(&server, &temp, || {});
            updater.update();
            let view = when(&updater, is_done);
            let problem = match view.activity {
                Activity::UpdateFailed(problem) => problem,
                other => panic!("{name}: {other:?}"),
            };
            let expected = match name {
                "sum" | "size" => problem == Problem::WrongFile,
                "cut" => matches!(problem, Problem::CutOff | Problem::Connection(_)),
                "gone" => problem == Problem::Status(404),
                _ => matches!(problem, Problem::Elsewhere(_)),
            };
            assert!(expected, "{name}: {problem:?}");
            let left: Vec<_> = std::fs::read_dir(updates(&temp)).unwrap().map(|file| file.unwrap().file_name()).collect();
            assert_eq!(left, ["last.json"], "{name}");
        }
    }

    #[test]
    fn a_download_shows_how_far_it_is_and_stops_at_once() {
        let temp = Temp::new("stops");
        let bytes = vec![5; 20 << 20];
        let server = publishing(&bytes, Reply { pause: Duration::from_millis(20), ..Reply::of(bytes.clone()) });
        let updater = asking(&server, &temp, || {});
        updater.update();
        let halfway = |view: &View| matches!(view.activity, Activity::Downloading { done, total } if done > 1 << 20 && done < total);
        when(&updater, halfway);
        updater.cancel();
        assert_eq!(updater.view().activity, Activity::Nothing);
        // Another one doesn't get in its way.
        server.answer("/setup.exe", Reply::of(bytes.clone()));
        updater.update();
        assert_eq!(when(&updater, is_done).activity, Activity::Ready);
        let since = Instant::now();
        while std::fs::read_dir(updates(&temp)).unwrap().count() != 2 {
            assert!(since.elapsed() < Duration::from_secs(20), "the canceled download is still there");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
