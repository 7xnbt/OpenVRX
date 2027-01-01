//! `IVRApplications`: the programs that are registered, and which one runs.

use std::ffi::{c_char, c_void};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use openvrx_client::identity::APP_KEY_VARIABLE;
use openvrx_client::ClientError;
use openvrx_ipc::session::{AppErrorCode, AppRequest, AppResponse, RegisteredApplication, SceneState};

use crate::abi::{error_codes, method, In, Method, Name, Out, Text};
use crate::names;
use crate::program::{Known, Program};

/// The methods.  OpenVRX doesn't open files for programs, so those about
/// types of files (`MimeType`) say that no application does.
pub const METHODS: &[Method] = &[
    method("AddApplicationManifest", add_application_manifest),
    method("RemoveApplicationManifest", remove_application_manifest),
    method("IsApplicationInstalled", is_application_installed),
    method("GetApplicationCount", get_application_count),
    method("GetApplicationKeyByIndex", get_application_key_by_index),
    method("GetApplicationKeyByProcessId", get_application_key_by_process_id),
    method("LaunchApplication", launch_application),
    method("LaunchTemplateApplication", launch_template_application),
    method("LaunchApplicationFromMimeType", launch_application_from_mime_type),
    method("LaunchDashboardOverlay", launch_dashboard_overlay),
    method("CancelApplicationLaunch", cancel_application_launch),
    method("IdentifyApplication", identify_application),
    method("GetApplicationProcessId", get_application_process_id),
    method("GetApplicationsErrorNameFromEnum", get_applications_error_name_from_enum),
    method("GetApplicationPropertyString", get_application_property_string),
    method("GetApplicationPropertyBool", get_application_property_bool),
    method("GetApplicationPropertyUint64", get_application_property_uint64),
    method("SetApplicationAutoLaunch", set_application_auto_launch),
    method("GetApplicationAutoLaunch", get_application_auto_launch),
    method("SetDefaultApplicationForMimeType", set_default_application_for_mime_type),
    method("GetDefaultApplicationForMimeType", get_default_application_for_mime_type),
    method("GetApplicationSupportedMimeTypes", get_application_supported_mime_types),
    method("GetApplicationsThatSupportMimeType", get_applications_that_support_mime_type),
    method("GetApplicationLaunchArguments", get_application_launch_arguments),
    method("GetStartingApplication", get_starting_application),
    method("GetTransitionState", get_transition_state),
    method("GetSceneApplicationState", get_scene_application_state),
    method("PerformApplicationPrelaunchCheck", perform_application_prelaunch_check),
    method("GetApplicationsTransitionStateNameFromEnum", get_applications_transition_state_name_from_enum),
    method("GetSceneApplicationStateNameFromEnum", get_scene_application_state_name_from_enum),
    method("IsQuitUserPromptRequested", is_quit_user_prompt_requested),
    method("LaunchInternalProcess", launch_internal_process),
    method("RegisterSubprocess", register_subprocess),
    method("GetCurrentSceneProcessId", get_current_scene_process_id),
];

error_codes! {
    /// Why something about an application can't be done
    /// (`EVRApplicationError`).
    pub struct ApplicationError, failed = IPC_FAILED {
        /// It can.
        NONE = 0,
        /// There is no such manifest.
        NO_MANIFEST = 101,
        /// No application opens such files.
        NO_APPLICATION = 102,
        /// There aren't as many applications.
        INVALID_INDEX = 103,
        /// There is no application with this key or process.
        UNKNOWN_APPLICATION = 104,
        /// The runtime can't be reached.
        IPC_FAILED = 105,
        /// It runs already.
        ALREADY_RUNNING = 106,
        /// The manifest can't be read.
        INVALID_MANIFEST = 107,
        /// It isn't what the method is for.
        INVALID_APPLICATION = 108,
        /// It can't be started.
        LAUNCH_FAILED = 109,
        /// Only something made from it can be started.
        IS_TEMPLATE = 114,
        /// The text is longer than the buffer.
        BUFFER_TOO_SMALL = 200,
        /// The property has no value.
        PROPERTY_NOT_SET = 201,
        /// There is no such property, or it has another type.
        UNKNOWN_PROPERTY = 202,
        /// The program passed nonsense.
        INVALID_PARAMETER = 203,
        /// This runtime can't do it.
        NOT_IMPLEMENTED = 300,
    }
}

/// Numbers of `EVRApplicationProperty`.
mod property {
    pub const NAME: i32 = 0;
    pub const LAUNCH_TYPE: i32 = 11;
    pub const WORKING_DIRECTORY: i32 = 12;
    pub const BINARY_PATH: i32 = 13;
    pub const ARGUMENTS: i32 = 14;
    pub const URL: i32 = 15;
    pub const DESCRIPTION: i32 = 50;
    pub const NEWS_URL: i32 = 51;
    pub const IMAGE_PATH: i32 = 52;
    pub const SOURCE: i32 = 53;
    pub const ACTION_MANIFEST: i32 = 54;
    pub const IMAGE_PATH_CAPSULE: i32 = 55;
    pub const IS_DASHBOARD_OVERLAY: i32 = 60;
    pub const IS_TEMPLATE: i32 = 61;
    pub const IS_INSTANCED: i32 = 62;
    pub const IS_INTERNAL: i32 = 63;
    pub const WANTS_PAUSE_IN_STANDBY: i32 = 64;
    pub const IS_HIDDEN: i32 = 65;
    pub const LAST_LAUNCH_TIME: i32 = 70;
}

/// How long the list is the same without anything happening.  Programs read
/// all of it, one property at a time.
const LIST_IS_KNOWN_FOR: Duration = Duration::from_millis(500);

/// What has to be remembered.
#[derive(Debug, Default)]
pub struct State {
    list: Known<Arc<Vec<RegisteredApplication>>>,
}

/// Every application that is registered or runs.
fn list(program: &Program) -> Arc<Vec<RegisteredApplication>> {
    let ask = || match program.link().app(AppRequest::GetRegisteredApplications) {
        Ok(AppResponse::RegisteredApplications { applications }) => Some(Arc::new(applications)),
        other => {
            tracing::warn!(?other, "the runtime doesn't list the applications");
            None
        }
    };
    program.states.applications.list.get(program.link(), LIST_IS_KNOWN_FOR, ask).unwrap_or_default()
}

fn find(program: &Program, key: &Text) -> Result<RegisteredApplication, ApplicationError> {
    let key = key.or_empty();
    list(program).iter().find(|application| application.key == key).cloned().ok_or(ApplicationError::UNKNOWN_APPLICATION)
}

/// The program's list of actions, as it was registered with the program.
pub(super) fn own_action_manifest(program: &Program) -> Option<String> {
    let key = own_key(program);
    list(program).iter().find(|application| application.key == key).map(|application| application.action_manifest.clone())
}

/// The key this program has, which may not be the one it began with.
fn own_key(program: &Program) -> String {
    let pid = std::process::id();
    let given = list(program).iter().find(|application| application.pid == Some(pid)).map(|application| application.key.clone());
    given.unwrap_or_else(|| program.link().identity().app_key.clone())
}

fn failure(error: &ClientError, otherwise: ApplicationError) -> ApplicationError {
    match error.code() {
        None => ApplicationError::IPC_FAILED,
        Some(AppErrorCode::NotImplemented) => ApplicationError::NOT_IMPLEMENTED,
        Some(AppErrorCode::NotFound) if otherwise != ApplicationError::INVALID_MANIFEST => ApplicationError::UNKNOWN_APPLICATION,
        Some(AppErrorCode::NotFound) => ApplicationError::NO_MANIFEST,
        Some(_) => otherwise,
    }
}

/// Ask the runtime for something.
fn tell(program: &Program, request: AppRequest, otherwise: ApplicationError) -> ApplicationError {
    let done = program.link().tell(request);
    program.states.applications.list.forget();
    match done {
        Ok(()) => ApplicationError::NONE,
        Err(error) => {
            tracing::warn!("the runtime doesn't do it: {error}");
            failure(&error, otherwise)
        }
    }
}

// -------------------------------------------------------------------- The list

fn manifest_path(path: &Text) -> Result<String, ApplicationError> {
    let path = path.get().filter(|path| !path.is_empty()).ok_or(ApplicationError::INVALID_PARAMETER)?;
    // The runtime has another working directory.
    Ok(std::path::absolute(path).map_or_else(|_| path.to_owned(), |path| path.to_string_lossy().into_owned()))
}

fn add_application_manifest(program: &Program, path: Text, temporary: bool) -> ApplicationError {
    match manifest_path(&path) {
        Ok(path) => tell(program, AppRequest::AddManifest { path, temporary }, ApplicationError::INVALID_MANIFEST),
        Err(code) => code,
    }
}

fn remove_application_manifest(program: &Program, path: Text) -> ApplicationError {
    match manifest_path(&path) {
        Ok(path) => tell(program, AppRequest::RemoveManifest { path }, ApplicationError::INVALID_MANIFEST),
        Err(code) => code,
    }
}

fn is_application_installed(program: &Program, key: Text) -> bool {
    find(program, &key).is_ok()
}

fn get_application_count(program: &Program) -> u32 {
    list(program).len() as u32
}

fn write_key(key: &str, out: Out<c_char>, room: u32) -> ApplicationError {
    if out.write_text(key, room) > room || !out.is_wanted() {
        ApplicationError::BUFFER_TOO_SMALL
    } else {
        ApplicationError::NONE
    }
}

fn get_application_key_by_index(program: &Program, index: u32, out: Out<c_char>, room: u32) -> ApplicationError {
    match list(program).get(index as usize) {
        Some(application) => write_key(&application.key, out, room),
        None => {
            out.write_text("", room);
            ApplicationError::INVALID_INDEX
        }
    }
}

fn get_application_key_by_process_id(program: &Program, pid: u32, out: Out<c_char>, room: u32) -> ApplicationError {
    let found = list(program).iter().find(|application| application.pid == Some(pid)).map(|application| application.key.clone());
    match found.or_else(|| (pid == std::process::id()).then(|| own_key(program))) {
        Some(key) => write_key(&key, out, room),
        None => {
            out.write_text("", room);
            ApplicationError::UNKNOWN_APPLICATION
        }
    }
}

fn get_application_process_id(program: &Program, key: Text) -> u32 {
    find(program, &key).ok().and_then(|application| application.pid).unwrap_or(0)
}

/// Programs that know their own key tell it, so that the runtime doesn't
/// take them for a stranger.
fn identify_application(program: &Program, pid: u32, key: Text) -> ApplicationError {
    if let Err(code) = find(program, &key) {
        return code;
    }
    let pid = if pid == 0 { std::process::id() } else { pid };
    let request = AppRequest::IdentifyApplication { pid, key: key.or_empty().to_owned() };
    tell(program, request, ApplicationError::INVALID_PARAMETER)
}

/// A process the program has started belongs to it.
fn register_subprocess(program: &Program, pid: u32) -> ApplicationError {
    tell(program, AppRequest::IdentifyApplication { pid, key: own_key(program) }, ApplicationError::INVALID_PARAMETER)
}

// ------------------------------------------------------------------ Properties

/// A property that is text.  SteamVR lets some be empty, and says of others
/// that they aren't set then.
fn text_property(application: &RegisteredApplication, id: i32) -> Result<&str, ApplicationError> {
    let (text, may_be_empty) = match id {
        property::NAME => (application.name.as_str(), true),
        property::LAUNCH_TYPE => (if application.binary.is_empty() && !application.url.is_empty() { "url" } else { "binary" }, true),
        property::WORKING_DIRECTORY => (application.working_directory.as_str(), false),
        property::BINARY_PATH => (application.binary.as_str(), false),
        property::ARGUMENTS => (application.arguments.as_str(), false),
        property::URL => (application.url.as_str(), false),
        property::DESCRIPTION => (application.description.as_str(), true),
        property::NEWS_URL => ("", true),
        property::IMAGE_PATH => (application.image.as_str(), false),
        property::SOURCE => (application.source.as_str(), false),
        property::ACTION_MANIFEST => (application.action_manifest.as_str(), false),
        property::IMAGE_PATH_CAPSULE => ("", false),
        _ => return Err(ApplicationError::UNKNOWN_PROPERTY),
    };
    if text.is_empty() && !may_be_empty {
        return Err(ApplicationError::PROPERTY_NOT_SET);
    }
    Ok(text)
}

fn flag_property(application: &RegisteredApplication, id: i32) -> Result<bool, ApplicationError> {
    match id {
        property::IS_DASHBOARD_OVERLAY => Ok(application.dashboard_overlay),
        property::IS_TEMPLATE => Ok(application.template),
        property::IS_INSTANCED if application.instanced => Ok(true),
        property::IS_INSTANCED => Err(ApplicationError::PROPERTY_NOT_SET),
        property::IS_HIDDEN => Ok(application.hidden),
        property::IS_INTERNAL | property::WANTS_PAUSE_IN_STANDBY => Ok(false),
        _ => Err(ApplicationError::UNKNOWN_PROPERTY),
    }
}

fn get_application_property_string(program: &Program, key: Text, id: i32, out: Out<c_char>, room: u32, error: Out<i32>) -> u32 {
    let application = find(program, &key);
    let text = application.as_ref().map_err(|code| *code).and_then(|application| text_property(application, id));
    let needed = out.write_text(text.unwrap_or_default(), room);
    let code = text.err().unwrap_or(if needed > room { ApplicationError::BUFFER_TOO_SMALL } else { ApplicationError::NONE });
    error.write(code.0);
    needed
}

fn get_application_property_bool(program: &Program, key: Text, id: i32, error: Out<i32>) -> bool {
    let flag = find(program, &key).and_then(|application| flag_property(&application, id));
    error.write(flag.err().unwrap_or(ApplicationError::NONE).0);
    flag.unwrap_or(false)
}

fn get_application_property_uint64(program: &Program, key: Text, id: i32, error: Out<i32>) -> u64 {
    let number = find(program, &key).and_then(|application| match id {
        property::LAST_LAUNCH_TIME => Ok(application.last_launch),
        _ => Err(ApplicationError::UNKNOWN_PROPERTY),
    });
    error.write(number.err().unwrap_or(ApplicationError::NONE).0);
    number.unwrap_or(0)
}

fn set_application_auto_launch(program: &Program, key: Text, enabled: bool) -> ApplicationError {
    let request = AppRequest::SetAutoLaunch { key: key.or_empty().to_owned(), enabled };
    tell(program, request, ApplicationError::INVALID_APPLICATION)
}

fn get_application_auto_launch(program: &Program, key: Text) -> bool {
    find(program, &key).is_ok_and(|application| application.auto_launch)
}

// -------------------------------------------------------------------- Starting

/// What prevents an application from being started.
fn obstacle(program: &Program, key: &Text) -> Option<ApplicationError> {
    match find(program, key) {
        Err(code) => Some(code),
        Ok(application) if application.template => Some(ApplicationError::IS_TEMPLATE),
        Ok(application) if application.pid.is_some() => Some(ApplicationError::ALREADY_RUNNING),
        Ok(_) => None,
    }
}

fn launch(program: &Program, key: &Text, instance: Option<String>, overrides: Vec<(String, String)>) -> ApplicationError {
    let request = AppRequest::LaunchRegistered { key: key.or_empty().to_owned(), instance, overrides, arguments: String::new() };
    tell(program, request, ApplicationError::LAUNCH_FAILED)
}

fn launch_application(program: &Program, key: Text) -> ApplicationError {
    obstacle(program, &key).unwrap_or_else(|| launch(program, &key, None, Vec::new()))
}

/// `AppOverrideKeys_t`: a property of an application made from a template.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Override {
    key: *const c_char,
    value: *const c_char,
}

fn launch_template_application(program: &Program, template: Text, key: Text, overrides: In<Override>, count: u32) -> ApplicationError {
    match find(program, &template) {
        Err(code) => return code,
        Ok(application) if !application.template => return ApplicationError::INVALID_APPLICATION,
        Ok(_) => {}
    }
    if key.or_empty().is_empty() {
        return ApplicationError::INVALID_PARAMETER;
    }
    // SAFETY: the program passes text that ends with a zero, or null.
    let text = |address| unsafe { <Text as crate::abi::Argument>::from_raw(address) }.or_empty().to_owned();
    let overrides = overrides.read_all(count as usize).into_iter().map(|pair| (text(pair.key), text(pair.value))).collect();
    launch(program, &template, Some(key.or_empty().to_owned()), overrides)
}

fn launch_dashboard_overlay(program: &Program, key: Text) -> ApplicationError {
    match find(program, &key) {
        Err(code) => code,
        Ok(application) if !application.dashboard_overlay => ApplicationError::INVALID_APPLICATION,
        Ok(application) if application.pid.is_some() => ApplicationError::NONE,
        Ok(_) => launch(program, &key, None, Vec::new()),
    }
}

/// Nothing waits between being asked for and being started.
fn cancel_application_launch(_: &Program, _key: Text) -> bool {
    false
}

fn perform_application_prelaunch_check(program: &Program, key: Text) -> ApplicationError {
    obstacle(program, &key).unwrap_or(ApplicationError::NONE)
}

/// Replace this process by another one, which is the same application for
/// the runtime.
fn launch_internal_process(program: &Program, binary: Text, arguments: Text, folder: Text) -> ApplicationError {
    let Some(binary) = binary.get().filter(|path| !path.is_empty()) else { return ApplicationError::INVALID_PARAMETER };
    let folder = folder.get().filter(|folder| !folder.is_empty()).map(Path::new).or_else(|| Path::new(binary).parent());
    let mut command = Command::new(binary);
    #[cfg(windows)]
    command.raw_arg(arguments.or_empty());
    #[cfg(not(windows))]
    match split(arguments.or_empty()) {
        Some(arguments) => command.args(arguments),
        None => return ApplicationError::INVALID_PARAMETER,
    };
    command.env(APP_KEY_VARIABLE, own_key(program));
    if let Some(folder) = folder.filter(|folder| !folder.as_os_str().is_empty()) {
        command.current_dir(folder);
    }
    match command.spawn() {
        Ok(child) => {
            tracing::info!(binary, pid = child.id(), "the program goes on in another process");
            ApplicationError::NONE
        }
        Err(error) => {
            tracing::warn!(binary, %error, "the program can't go on in another process");
            ApplicationError::LAUNCH_FAILED
        }
    }
}

/// The arguments in a line, taken apart at spaces.  Quotes and backslashes
/// keep them together as in a shell; nothing else has a meaning.  `None` when
/// a quote doesn't end.
#[cfg(any(test, not(windows)))]
fn split(line: &str) -> Option<Vec<String>> {
    let (mut arguments, mut present) = (Vec::new(), None::<String>);
    let mut quote = None;
    let mut letters = line.chars();
    while let Some(letter) = letters.next() {
        match (letter, quote) {
            (letter, Some(open)) if letter == open => quote = None,
            ('\\', None | Some('"')) => {
                let next = letters.next();
                let kept = quote.is_some() && !matches!(next, Some('"' | '\\' | '$' | '`'));
                present.get_or_insert_default().extend(kept.then_some('\\').into_iter().chain(next));
            }
            ('\'' | '"', None) => {
                present.get_or_insert_default();
                quote = Some(letter);
            }
            (letter, None) if letter.is_ascii_whitespace() => arguments.extend(present.take()),
            (letter, _) => present.get_or_insert_default().push(letter),
        }
    }
    arguments.extend(present);
    quote.is_none().then_some(arguments)
}

/// Arguments for a program that already runs, when somebody starts it again.
fn get_application_launch_arguments(_: &Program, _handle: u32, out: Out<c_char>, room: u32) -> u32 {
    out.write_text("", room);
    0
}

// -------------------------------------------------------------- Types of files

fn launch_application_from_mime_type(_: &Program, _kind: Text, _arguments: Text) -> ApplicationError {
    ApplicationError::NO_APPLICATION
}

fn set_default_application_for_mime_type(_: &Program, _key: Text, _kind: Text) -> ApplicationError {
    ApplicationError::NOT_IMPLEMENTED
}

fn get_default_application_for_mime_type(_: &Program, _kind: Text, out: Out<c_char>, room: u32) -> bool {
    out.write_text("", room);
    false
}

fn get_application_supported_mime_types(_: &Program, _key: Text, out: Out<c_char>, room: u32) -> bool {
    out.write_text("", room);
    false
}

fn get_applications_that_support_mime_type(_: &Program, _kind: Text, out: Out<c_char>, room: u32) -> u32 {
    out.write_text("", room);
    0
}

// ------------------------------------------------- The program that draws the world

fn get_starting_application(program: &Program, out: Out<c_char>, room: u32) -> ApplicationError {
    let scene = program.scene_application();
    write_key(if scene.state == SceneState::Starting { &scene.key } else { "" }, out, room)
}

/// `EVRSceneApplicationState`.
fn get_scene_application_state(program: &Program) -> i32 {
    match program.scene_application().state {
        SceneState::None => 0,
        SceneState::Starting => 1,
        SceneState::Quitting => 2,
        SceneState::Running => 3,
    }
}

/// `EVRApplicationTransitionState`, which the state of the scene took the
/// place of.
fn get_transition_state(program: &Program) -> i32 {
    match program.scene_application().state {
        SceneState::None | SceneState::Running => 0,
        SceneState::Quitting => 10,
        SceneState::Starting => 20,
    }
}

fn get_current_scene_process_id(program: &Program) -> u32 {
    program.scene_application().pid
}

/// Nobody asks the user whether a game should really end.
fn is_quit_user_prompt_requested(_: &Program) -> bool {
    false
}

// ----------------------------------------------------------------------- Names

fn get_applications_error_name_from_enum(_: &Program, error: i32) -> Name {
    names::of("EVRApplicationError", error)
}

fn get_scene_application_state_name_from_enum(_: &Program, state: i32) -> Name {
    names::of("EVRSceneApplicationState", state)
}

fn get_applications_transition_state_name_from_enum(_: &Program, state: i32) -> Name {
    names::of("EVRApplicationTransitionState", state)
}

const _: () = assert!(size_of::<Override>() == 2 * size_of::<*const c_void>());

#[cfg(test)]
mod tests {
    use super::*;

    /// As SteamVR answers for its own entries.
    #[test]
    fn properties_without_a_value_say_so() {
        let application = RegisteredApplication { name: "Music".into(), binary: r"C:\Music\music.exe".into(), ..Default::default() };
        let text = |id| text_property(&application, id);
        assert_eq!((text(0), text(11), text(13)), (Ok("Music"), Ok("binary"), Ok(r"C:\Music\music.exe")));
        assert_eq!((text(50), text(51)), (Ok(""), Ok("")));
        assert_eq!((text(52), text(54)), (Err(ApplicationError::PROPERTY_NOT_SET), Err(ApplicationError::PROPERTY_NOT_SET)));
        assert_eq!((text(70), text(99)), (Err(ApplicationError::UNKNOWN_PROPERTY), Err(ApplicationError::UNKNOWN_PROPERTY)));
        let flag = |id| flag_property(&application, id);
        assert_eq!((flag(60), flag(61), flag(63), flag(64)), (Ok(false), Ok(false), Ok(false), Ok(false)));
        assert_eq!((flag(62), flag(99)), (Err(ApplicationError::PROPERTY_NOT_SET), Err(ApplicationError::UNKNOWN_PROPERTY)));

        let link = RegisteredApplication { url: "steam://launch/42/VR".into(), ..Default::default() };
        assert_eq!((text_property(&link, 11), text_property(&link, 13)), (Ok("url"), Err(ApplicationError::PROPERTY_NOT_SET)));
    }

    #[test]
    fn a_line_is_taken_apart_like_a_shell_does() {
        let split = |line| super::split(line).map(|arguments| arguments.join("|"));
        for (line, arguments) in [
            ("", ""),
            ("  -vr \t --file  x ", "-vr|--file|x"),
            (r#"-movie "a b" 'c "d" \e' f\ g"#, r#"-movie|a b|c "d" \e|f g"#),
            (r#"--name="My tool" "" x"#, "--name=My tool||x"),
            (r#""C:\folder" "say \"hi\" \\""#, r#"C:\folder|say "hi" \"#),
            ("$HOME;ls *", "$HOME;ls|*"),
        ] {
            assert_eq!(split(line).as_deref(), Some(arguments), "{line}");
        }
        assert_eq!((split("'open"), split("\"open")), (None, None));
    }
}
