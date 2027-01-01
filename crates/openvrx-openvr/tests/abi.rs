//! The library as a program of g++ sees it.
//!
//! Windows and Linux differ in how structures are returned, passed and packed.
//! The other tests call the library from Rust, and could make the same mistake
//! as the library.  So `abi/calls.cpp` declares everything once more in C++,
//! and calls every method that returns a structure or gets one by value, as a
//! method of an object and as a function in a table.  What it sees has to be
//! what Rust sees.
//!
//! This needs `g++`.  Without one the tests say so and pass.

#![cfg(target_os = "linux")]

#[macro_use]
mod common;

use std::ffi::{c_char, c_void};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use common::{text, Form, Interface, Library, OVERLAY, SCENE};
use openvrx_openvr::abi::{method, method_returning_struct, slots, tables, Method, Out, StructAnswer};
use openvrx_openvr::program::Program;
use openvrx_openvr::types::{Color, ControllerState, Matrix34, Matrix44, Rect2, Vector2};
use openvrx_sessions::testing::{TestRuntime, LEFT};

/// Result, name and arguments of the methods that `calls.cpp` calls.
const DECLARATIONS: &[(&str, &[[&str; 3]])] = &[
    (
        "IVRSystem_026",
        &[
            ["Matrix44", "GetProjectionMatrix", "int32_t, float, float"],
            ["Matrix34", "GetEyeToHeadTransform", "int32_t"],
            ["Matrix34", "GetSeatedZeroPoseToStandingAbsoluteTrackingPose", ""],
            ["Matrix34", "GetRawZeroPoseToStandingAbsoluteTrackingPose", ""],
            ["Matrix34", "GetMatrix34TrackedDeviceProperty", "uint32_t, int32_t, int32_t *"],
            ["AreaMesh", "GetHiddenAreaMesh", "int32_t, int32_t"],
            ["bool", "GetControllerState", "uint32_t, ControllerState *, uint32_t"],
        ],
    ),
    ("IVRSystem_012", &[["Distortion", "ComputeDistortion", "int32_t, float, float"], ["AreaMesh", "GetHiddenAreaMesh", "int32_t"]]),
    (
        "IVRCompositor_029",
        &[["void", "FadeToColor", "float, float, float, float, float, bool"], ["Color", "GetCurrentFadeColor", "bool"]],
    ),
    ("IVRChaperone_004", &[["int32_t", "GetCalibrationState", ""], ["void", "SetSceneColor", "Color"]]),
    (
        "IVROverlay_029",
        &[
            ["int32_t", "GetTransformForOverlayCoordinates", "uint64_t, int32_t, Vector2, Matrix34 *"],
            ["void", "SetKeyboardPositionForOverlay", "uint64_t, Rect2"],
        ],
    ),
];

/// Methods that only show how they are called.  The names are those of
/// `IVRChaperone_004`, whose slots they take.
const ECHO: &[(&str, [&str; 3])] = &[
    ("GetCalibrationState", ["void", "TakesEverything", "float *, Color, float, Rect2, Vector2, uint32_t, float, Color, Vector2"]),
    ("GetPlayAreaSize", ["Color", "ReturnsColor", "uint32_t, Color, float"]),
    ("GetPlayAreaRect", ["Matrix34", "ReturnsMatrix", "uint32_t, Vector2, float"]),
    ("ReloadInfo", ["AreaMesh", "ReturnsMesh", "uint32_t, const Vector2 *"]),
    ("SetSceneColor", ["Distortion", "ReturnsDistortion", "Vector2, Vector2, Vector2"]),
];

/// An interface as a class and as a structure of functions.
fn declare(name: &str, slots: &[Option<&[&str; 3]>]) -> String {
    let (mut object, mut table) = (format!("struct Object_{name} {{\n"), format!("struct Table_{name} {{\n"));
    for (slot, declaration) in slots.iter().enumerate() {
        match declaration {
            Some([result, method, arguments]) => {
                let _ = writeln!(object, "    virtual {result} {method}({arguments}) = 0;");
                let _ = writeln!(table, "    {result} (*{method})({arguments});");
            }
            None => {
                let _ = writeln!(object, "    virtual void slot{slot}() = 0;");
                let _ = writeln!(table, "    void (*slot{slot})();");
            }
        }
    }
    format!("{object}}};\n{table}}};\n")
}

fn interfaces() -> String {
    let mut header = String::new();
    for (name, declarations) in DECLARATIONS {
        let methods = slots::methods(name).expect("interfaces.txt has it");
        let found: Vec<_> = methods.iter().map(|method| declarations.iter().find(|[_, name, _]| name == method)).collect();
        assert_eq!(found.iter().flatten().count(), declarations.len(), "{name} has all of them");
        header += &declare(name, &found);
    }
    let methods = slots::methods("IVRChaperone_004").expect("interfaces.txt has it");
    let echo: Vec<_> = methods.iter().map(|method| ECHO.iter().find(|(name, _)| name == method).map(|(_, declaration)| declaration)).collect();
    header + &declare("IVRTest", &echo)
}

/// `calls.cpp`, compiled.  `None` without a compiler.
fn calls() -> Option<&'static libloading::Library> {
    static CALLS: OnceLock<Option<libloading::Library>> = OnceLock::new();
    CALLS
        .get_or_init(|| {
            if Command::new("g++").arg("--version").output().is_err() {
                eprintln!("SKIPPED: there is no g++, so nobody checks here how C++ programs call the library");
                return None;
            }
            let folder = std::env::temp_dir().join(format!("openvrx-abi-{}", std::process::id()));
            std::fs::create_dir_all(&folder).expect("a folder for the compiler");
            std::fs::write(folder.join("interfaces.h"), interfaces()).expect("a file for the compiler");
            let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/abi/calls.cpp");
            let library = folder.join("calls.so");
            let mut compiler = Command::new("g++");
            compiler.args(["-std=c++17", "-O2", "-Wall", "-Wextra", "-Werror", "-Wno-invalid-offsetof", "-Wno-non-virtual-dtor", "-shared", "-fPIC", "-I"]);
            let output = compiler.arg(&folder).arg(&source).arg("-o").arg(&library).output().expect("g++ runs");
            assert!(output.status.success(), "g++ refuses the test:\n{}", String::from_utf8_lossy(&output.stderr));
            // SAFETY: it is the library just made, which does nothing by itself.
            let calls = unsafe { libloading::Library::new(&library) }.expect("the compiled test can be loaded");
            let _ = std::fs::remove_dir_all(&folder);
            Some(calls)
        })
        .as_ref()
}

/// What `calls.cpp` saw.
fn seen(calls: &libloading::Library, function: &str, address: *const c_void) -> String {
    // SAFETY: the function is one of `calls.cpp` with this type, and the
    // address belongs to the interface it is for.
    unsafe {
        let function = calls.get::<unsafe extern "C" fn(*const c_void) -> *const c_char>(function.as_bytes()).expect("calls.cpp has it");
        text(function(address))
    }
}

/// The same for both forms of an interface.
fn seen_in(calls: &libloading::Library, function: &str, interface: &Interface) -> String {
    let form = if interface.form == Form::Object { "Object" } else { "Table" };
    seen(calls, &format!("{function}{form}"), interface.address)
}

/// A line as `calls.cpp` writes it.
fn bits(name: &str, numbers: impl IntoIterator<Item = f32>) -> String {
    numbers.into_iter().fold(name.to_owned(), |line, number| format!("{line} {:08x}", number.to_bits())) + "\n"
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Mesh {
    vertices: *const Vector2,
    count: u32,
}

#[test]
fn structures_have_the_same_layout() {
    let Some(calls) = calls() else { return };
    // SAFETY: the function has this type.
    let seen = unsafe { text(calls.get::<unsafe extern "C" fn() -> *const c_char>(b"structures").expect("calls.cpp has it")()) };
    // The same numbers that the library is compiled with (`layouts!` and the
    // checks beside it).
    let expected = "\
Vector2 8
Vector3 12
Vector4 16
Matrix34 48
Matrix44 64
Color 16
Rect2 16
Quad 48
Distortion 24
AreaMesh 16 8
Bounds 16
Pose 80 48 72 76
Texture 16 8
DepthInfo 80 8 72
MotionInfo 72 8
TextureWithMotion 64 144 216 16 64 144
TextureWithDepth 96 16
VulkanTexture 64 40 56
VulkanTextureArray 72 64
Event 60 12
ControllerState 60 4 12 20
FrameTiming 188 24 96 176 184
CumulativeStats 112 64
TextureMap 20 4 12 16
Model 28 8 12 20 24
ComponentState 100
ActionSet 32 28
DigitalAction 24 16 20
AnalogAction 48 16 40
PoseAction 96 16
OriginInfo 144 12
OverlayView 40 8 24
PropertyRead 32 16
";
    assert_eq!(seen, expected);
}

#[test]
fn the_system_answers_a_cpp_program() {
    let Some(calls) = calls() else { return };
    let library = Library::load();
    let test = TestRuntime::start();
    test.set_input(LEFT, "/input/trigger/value", 1.0);
    test.display().change(|geometry| geometry.eyes[1].hidden_area = vec![[0.0, 0.0], [0.25, 0.0], [0.0, 0.125]]);
    let game = library.start(SCENE).expect("VR");
    for form in Form::BOTH {
        let system = game.interface("IVRSystem_026", form);
        let mut state = ControllerState::default();
        openvrx_sessions::testing::wait_until("the trigger is pulled", || {
            call!(system, GetControllerState(LEFT, &mut state, size_of::<ControllerState>() as u32) -> bool) && { state.pressed } != 0
        });
        let mut error = 0;
        let matrix = |name: &str, matrix: Matrix34| bits(name, matrix.0.into_iter().flatten());
        let projection = call!(system, GetProjectionMatrix(1i32, 0.1f32, 100.0f32) -> struct Matrix44);
        let mut expected = bits("GetProjectionMatrix", projection.0.into_iter().flatten());
        assert_eq!(projection.0[3], [0.0, 0.0, -1.0, 0.0]);
        let eye = call!(system, GetEyeToHeadTransform(1i32) -> struct Matrix34);
        assert!(eye.0[0][3] > 0.0, "the right eye is on the right");
        expected += &matrix("GetEyeToHeadTransform", eye);
        let seated = call!(system, GetSeatedZeroPoseToStandingAbsoluteTrackingPose() -> struct Matrix34);
        expected += &matrix("GetSeatedZeroPoseToStandingAbsoluteTrackingPose", seated);
        let raw = call!(system, GetRawZeroPoseToStandingAbsoluteTrackingPose() -> struct Matrix34);
        expected += &matrix("GetRawZeroPoseToStandingAbsoluteTrackingPose", raw);
        let property = call!(system, GetMatrix34TrackedDeviceProperty(0u32, 1027i32, &mut error) -> struct Matrix34);
        expected += &matrix("GetMatrix34TrackedDeviceProperty", property);
        let _ = writeln!(expected, "its error {error}");
        let mesh = call!(system, GetHiddenAreaMesh(1i32, 0i32) -> struct Mesh);
        assert!(mesh.count > 0, "the simulated headset hides its corners");
        let _ = writeln!(expected, "GetHiddenAreaMesh {}", mesh.count);
        // SAFETY: that is what the interface promises.
        for corner in unsafe { std::slice::from_raw_parts(mesh.vertices, mesh.count as usize * 3) } {
            expected += &bits("a corner", corner.0);
        }
        let _ = writeln!(expected, "GetControllerState 1 7 9");
        let (pressed, touched, axes) = (state.pressed, state.touched, state.axes);
        let _ = writeln!(expected, "its buttons {pressed} {touched}");
        expected += &bits("its first axis", [axes[0].x, axes[0].y]);
        assert_eq!(seen_in(calls, "system", &system), expected, "{form:?}");

        let old = game.interface("IVRSystem_012", form);
        let distortion = call!(old, ComputeDistortion(1i32, 0.25f32, 0.75f32) -> struct [Vector2; 3]);
        let mesh = call!(old, GetHiddenAreaMesh(1i32) -> struct Mesh);
        let expected = bits("ComputeDistortion", distortion.iter().flat_map(|color| color.0)) + &format!("GetHiddenAreaMesh {}\n", mesh.count);
        assert_eq!(seen_in(calls, "oldSystem", &old), expected, "{form:?}");

        let compositor = game.interface("IVRCompositor_029", form);
        assert_eq!(seen_in(calls, "compositor", &compositor), bits("GetCurrentFadeColor", [0.25, 0.5, 0.75, 1.0]), "{form:?}");
        let chaperone = game.interface("IVRChaperone_004", form);
        let state = call!(chaperone, GetCalibrationState() -> i32);
        assert_eq!(seen_in(calls, "chaperone", &chaperone), format!("GetCalibrationState {state}\n"), "{form:?}");
    }
}

#[test]
fn overlays_answer_a_cpp_program() {
    let Some(calls) = calls() else { return };
    let library = Library::load();
    let _test = TestRuntime::start();
    let game = library.start(OVERLAY).expect("VR");
    for (number, form) in Form::BOTH.into_iter().enumerate() {
        let overlays = game.interface("IVROverlay_029", form);
        let key = std::ffi::CString::new(format!("test.abi.{number}")).expect("no zero in it");
        let mut handle = 0u64;
        assert_eq!(call!(overlays, CreateOverlay(key.as_ptr(), key.as_ptr(), &mut handle) -> i32), 0);
        let transform = Matrix34([[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 2.0], [0.0, 0.0, 1.0, -3.0]]);
        assert_eq!(call!(overlays, SetOverlayTransformAbsolute(handle, 1i32, &transform) -> i32), 0);
        let mut place = Matrix34::IDENTITY;
        assert_eq!(call!(overlays, GetTransformForOverlayCoordinates(handle, 1i32, Vector2([0.25, 0.75]), &mut place) -> i32), 0);
        assert!((place.0[0][3] - 0.75).abs() < 1e-4 && (place.0[1][3] - 2.25).abs() < 1e-4, "{place:?}");
        let expected = String::from("GetTransformForOverlayCoordinates 0\n") + &bits("the place", place.0.into_iter().flatten());
        let function: &[u8] = if form == Form::Object { b"overlayObject" } else { b"overlayTable" };
        // SAFETY: the function has this type, and the address and the handle
        // belong together.
        let seen = unsafe {
            let function = calls.get::<unsafe extern "C" fn(*const c_void, u64) -> *const c_char>(function).expect("calls.cpp has it");
            text(function(overlays.address, handle))
        };
        assert_eq!(seen, expected, "{form:?}");
    }
}

// ------------------------------------------------------------------ The echo

impl StructAnswer for Mesh {
    fn failed() -> Self {
        Self { vertices: std::ptr::null(), count: 0 }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Distortion([Vector2; 3]);

impl StructAnswer for Distortion {
    fn failed() -> Self {
        Self([Vector2([-1.0; 2]); 3])
    }
}

#[allow(clippy::too_many_arguments)] // that is what it is about
fn takes_everything(
    _: &Program,
    seen: Out<f32>,
    one: Color,
    two: f32,
    three: Rect2,
    four: Vector2,
    five: u32,
    six: f32,
    seven: Color,
    eight: Vector2,
) {
    let [upper, lower] = three.0;
    let all = [&one.0[..], &[two], &upper.0, &lower.0, &four.0, &[five as f32, six], &seven.0, &eight.0].concat();
    seen.write_all(all, 20);
}

fn returns_color(_: &Program, before: u32, color: Color, after: f32) -> Color {
    let [r, g, b, a] = color.0;
    Color([r + before as f32, g, b, a * after])
}

fn returns_matrix(_: &Program, before: u32, two: Vector2, after: f32) -> Matrix34 {
    Matrix34([[before as f32; 4], [two.0[0], two.0[1], 0.0, 0.0], [after; 4]])
}

fn returns_mesh(_: &Program, count: u32, vertices: *const Vector2) -> Mesh {
    Mesh { vertices, count }
}

fn returns_distortion(_: &Program, red: Vector2, green: Vector2, blue: Vector2) -> Distortion {
    Distortion([red, green, blue])
}

#[test]
fn structures_arrive_as_they_were_sent() {
    const METHODS: &[Method] = &[
        method("GetCalibrationState", takes_everything),
        method_returning_struct("GetPlayAreaSize", returns_color),
        method_returning_struct("GetPlayAreaRect", returns_matrix),
        method_returning_struct("ReloadInfo", returns_mesh),
        method_returning_struct("SetSceneColor", returns_distortion),
    ];
    const INTERFACES: &[tables::Interface] = &[tables::Interface { name: "IVRChaperone", methods: METHODS }];
    let Some(calls) = calls() else { return };
    // This puts the log in its place; the test uses the copy of the library
    // that it is linked with itself, where it can add methods.
    let _library = Library::load();
    let _test = TestRuntime::start();
    let mut code = -1;
    // SAFETY: text, and room for the code.
    let core = unsafe { openvrx_openvr::VRClientCoreFactory(c"IVRClientCore_003".as_ptr(), &mut code) };
    let core = Interface::of(core, Form::Object, &["Init", "Cleanup"]);
    let get = |name: &str| tables::get(INTERFACES, name).expect("it is in the list");
    let failed = seen(calls, "echoObject", get("IVRChaperone_004"));
    assert!(failed.contains("ReturnsMesh 0 0"), "nothing is served before VR begins: {failed}");

    assert_eq!(call!(core, Init(SCENE, c"".as_ptr()) -> i32), 0);
    let expected = bits("TakesEverything", (1..=19u8).map(f32::from).chain([0.0]))
        + &bits("ReturnsColor", [3.0, 3.0, 4.0, 30.0])
        + &bits("ReturnsMatrix", [1.0, 1.0, 1.0, 1.0, 2.0, 3.0, 0.0, 0.0, 4.0, 4.0, 4.0, 4.0])
        + "ReturnsMesh 4096 5\n"
        + &bits("ReturnsDistortion", [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    let seen_by_object = seen(calls, "echoObject", get("IVRChaperone_004"));
    let seen_by_table = seen(calls, "echoTable", get("FnTable:IVRChaperone_004"));
    call!(core, Cleanup());
    assert_eq!(seen_by_object, expected);
    assert_eq!(seen_by_table, expected);
}
