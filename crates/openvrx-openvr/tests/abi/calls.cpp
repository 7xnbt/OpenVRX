// What a C++ program does with OpenVR's interfaces, compiled by g++.
//
// The structures are declared here once more, from what is known about them
// and without the library's own declarations: two compilers have to come to
// the same result.  `interfaces.h` is written by the test: every interface as
// a class with virtual methods and as a structure of functions, with the
// methods in the order that the library's list says.

#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>

struct Vector2 { float v[2]; };
struct Vector3 { float v[3]; };
struct Vector4 { float v[4]; };
struct Matrix34 { float m[3][4]; };
struct Matrix44 { float m[4][4]; };
struct Color { float r, g, b, a; };
struct Rect2 { Vector2 topLeft, bottomRight; };
struct Quad { Vector3 corners[4]; };
struct Distortion { float red[2], green[2], blue[2]; };
struct AreaMesh { const Vector2 *vertices; uint32_t triangles; };
struct Bounds { float uMin, vMin, uMax, vMax; };

struct Pose {
    Matrix34 matrix;
    Vector3 velocity, angularVelocity;
    int32_t result;
    bool valid, connected;
};

struct Texture { void *handle; int32_t kind, colorSpace; };
struct TextureWithPose : Texture { Matrix34 pose; };
struct DepthInfo { void *handle; Matrix44 projection; Vector2 range; };
struct TextureWithDepth : Texture { DepthInfo depth; };
struct TextureWithPoseAndDepth : TextureWithPose { DepthInfo depth; };
struct MotionInfo { void *handle; Matrix44 delta; };
struct TextureWithMotion : TextureWithPoseAndDepth { MotionInfo motion; };
struct VulkanTexture {
    uint64_t image;
    void *device, *physicalDevice, *instance, *queue;
    uint32_t queueFamily, width, height, format, samples;
};
struct VulkanTextureArray : VulkanTexture { uint32_t index, size; };

// These were packed like this in the first version for Linux, and still are.
#pragma pack(push, 4)
struct Event {
    uint32_t kind, device;
    float age;
    union { uint64_t numbers[6]; void *pointer; float floats[12]; } data;
};
struct ControllerState {
    uint32_t packet;
    uint64_t pressed, touched;
    Vector2 axes[5];
};
struct FrameTiming {
    uint32_t size, frame, presents, late, dropped, flags;
    double vsync;
    float times[16];
    Pose head;
    uint32_t untilReady, untilShown;
    float transfer;
};
struct TextureMap { uint16_t width, height; const uint8_t *pixels; int32_t format; uint16_t levels; };
struct Model { const void *vertices; uint32_t vertexCount; const uint16_t *indices; uint32_t triangles; int32_t texture; };
#pragma pack(pop)

struct CumulativeStats { uint32_t pid, counts[15]; double times[5]; uint32_t withDepth; };
struct ComponentState { Matrix34 model, local; uint32_t properties; };
struct DigitalAction { bool active; uint64_t origin; bool state, changed; float time; };
struct AnalogAction { bool active; uint64_t origin; float x, y, z, dx, dy, dz, time; };
struct PoseAction { bool active; uint64_t origin; Pose pose; };
struct ActionSet { uint64_t set, restrict, secondary; uint32_t padding; int32_t priority; };
struct OriginInfo { uint64_t place; uint32_t device; char part[128]; };
struct OverlayView { uint64_t overlay; Texture texture; Bounds bounds; };
struct PropertyRead { int32_t id; void *buffer; uint32_t room, tag, needed; int32_t error; };

#include "interfaces.h"

namespace {

std::string text;

template <class... Numbers> void line(const char *name, Numbers... numbers) {
    text += name;
    ((text += " " + std::to_string(numbers)), ...);
    text += "\n";
}

// The bits of a structure of floats.
template <class T> void bits(const char *name, const T &value) {
    static_assert(sizeof(T) % 4 == 0);
    uint32_t words[sizeof(T) / 4];
    std::memcpy(words, &value, sizeof(T));
    text += name;
    for (uint32_t word : words) {
        char digits[10];
        std::snprintf(digits, sizeof digits, " %08x", word);
        text += digits;
    }
    text += "\n";
}

// The same source calls a method of an object and a function in a table.
template <class I> void useSystem(I &system) {
    int32_t error = -1;
    bits("GetProjectionMatrix", system.GetProjectionMatrix(1, 0.1f, 100.0f));
    bits("GetEyeToHeadTransform", system.GetEyeToHeadTransform(1));
    bits("GetSeatedZeroPoseToStandingAbsoluteTrackingPose", system.GetSeatedZeroPoseToStandingAbsoluteTrackingPose());
    bits("GetRawZeroPoseToStandingAbsoluteTrackingPose", system.GetRawZeroPoseToStandingAbsoluteTrackingPose());
    bits("GetMatrix34TrackedDeviceProperty", system.GetMatrix34TrackedDeviceProperty(0, 1027, &error));
    line("its error", error);
    AreaMesh mesh = system.GetHiddenAreaMesh(1, 0);
    line("GetHiddenAreaMesh", mesh.triangles);
    for (uint32_t i = 0; i < mesh.triangles * 3; i++)
        bits("a corner", mesh.vertices[i]);
    // Whatever stands around the structures must stay as it is.
    struct { uint32_t before; ControllerState state; uint32_t after; } guarded = {7, {}, 9};
    line("GetControllerState", system.GetControllerState(1, &guarded.state, sizeof(ControllerState)), guarded.before, guarded.after);
    line("its buttons", guarded.state.pressed, guarded.state.touched);
    bits("its first axis", guarded.state.axes[0]);
}

template <class I> void useOldSystem(I &system) {
    bits("ComputeDistortion", system.ComputeDistortion(1, 0.25f, 0.75f));
    AreaMesh mesh = system.GetHiddenAreaMesh(1);
    line("GetHiddenAreaMesh", mesh.triangles);
}

template <class I> void useCompositor(I &compositor) {
    compositor.FadeToColor(0.0f, 0.25f, 0.5f, 0.75f, 1.0f, false);
    bits("GetCurrentFadeColor", compositor.GetCurrentFadeColor(false));
}

template <class I> void useChaperone(I &chaperone) {
    chaperone.SetSceneColor(Color{0.1f, 0.2f, 0.3f, 0.4f});
    line("GetCalibrationState", chaperone.GetCalibrationState());
}

template <class I> void useOverlay(I &overlay, uint64_t handle) {
    Matrix34 place = {};
    line("GetTransformForOverlayCoordinates", overlay.GetTransformForOverlayCoordinates(handle, 1, Vector2{{0.25f, 0.75f}}, &place));
    bits("the place", place);
    overlay.SetKeyboardPositionForOverlay(handle, Rect2{{{0.25f, 0.5f}}, {{0.75f, 1.0f}}});
}

// Structures of every kind that methods get by value, in registers and, once
// those are used up, on the stack.
template <class I> void useEcho(I &echo) {
    float seen[20] = {};
    echo.TakesEverything(seen, Color{1, 2, 3, 4}, 5.0f, Rect2{{{6, 7}}, {{8, 9}}}, Vector2{{10, 11}}, 12, 13.0f, Color{14, 15, 16, 17}, Vector2{{18, 19}});
    bits("TakesEverything", seen);
    bits("ReturnsColor", echo.ReturnsColor(1, Color{2, 3, 4, 5}, 6.0f));
    bits("ReturnsMatrix", echo.ReturnsMatrix(1, Vector2{{2, 3}}, 4.0f));
    AreaMesh mesh = echo.ReturnsMesh(5, reinterpret_cast<const Vector2 *>(uintptr_t{0x1000}));
    line("ReturnsMesh", reinterpret_cast<uintptr_t>(mesh.vertices), mesh.triangles);
    bits("ReturnsDistortion", echo.ReturnsDistortion(Vector2{{1, 2}}, Vector2{{3, 4}}, Vector2{{5, 6}}));
}

const char *answer() { return text.c_str(); }

} // namespace

#define SIZE(type) sizeof(type)
#define AT(type, field) offsetof(type, field)

extern "C" const char *structures() {
    text.clear();
    line("Vector2", SIZE(Vector2));
    line("Vector3", SIZE(Vector3));
    line("Vector4", SIZE(Vector4));
    line("Matrix34", SIZE(Matrix34));
    line("Matrix44", SIZE(Matrix44));
    line("Color", SIZE(Color));
    line("Rect2", SIZE(Rect2));
    line("Quad", SIZE(Quad));
    line("Distortion", SIZE(Distortion));
    line("AreaMesh", SIZE(AreaMesh), AT(AreaMesh, triangles));
    line("Bounds", SIZE(Bounds));
    line("Pose", SIZE(Pose), AT(Pose, velocity), AT(Pose, result), AT(Pose, valid));
    line("Texture", SIZE(Texture), AT(Texture, kind));
    line("DepthInfo", SIZE(DepthInfo), AT(DepthInfo, projection), AT(DepthInfo, range));
    line("MotionInfo", SIZE(MotionInfo), AT(MotionInfo, delta));
    // Where what follows a texture begins.
    TextureWithMotion all;
    auto from = [&](const void *field) { return static_cast<const char *>(field) - reinterpret_cast<const char *>(&all); };
    line("TextureWithMotion", SIZE(TextureWithPose), SIZE(TextureWithPoseAndDepth), SIZE(TextureWithMotion), from(&all.pose),
         from(&all.TextureWithPoseAndDepth::depth), from(&all.motion));
    TextureWithDepth deep;
    line("TextureWithDepth", SIZE(TextureWithDepth), reinterpret_cast<char *>(&deep.depth) - reinterpret_cast<char *>(&deep));
    line("VulkanTexture", SIZE(VulkanTexture), AT(VulkanTexture, queueFamily), AT(VulkanTexture, samples));
    VulkanTextureArray array;
    line("VulkanTextureArray", SIZE(VulkanTextureArray), reinterpret_cast<char *>(&array.index) - reinterpret_cast<char *>(&array));
    line("Event", SIZE(Event), AT(Event, data));
    line("ControllerState", SIZE(ControllerState), AT(ControllerState, pressed), AT(ControllerState, touched), AT(ControllerState, axes));
    line("FrameTiming", SIZE(FrameTiming), AT(FrameTiming, vsync), AT(FrameTiming, head), AT(FrameTiming, untilReady), AT(FrameTiming, transfer));
    line("CumulativeStats", SIZE(CumulativeStats), AT(CumulativeStats, times));
    line("TextureMap", SIZE(TextureMap), AT(TextureMap, pixels), AT(TextureMap, format), AT(TextureMap, levels));
    line("Model", SIZE(Model), AT(Model, vertexCount), AT(Model, indices), AT(Model, triangles), AT(Model, texture));
    line("ComponentState", SIZE(ComponentState));
    line("ActionSet", SIZE(ActionSet), AT(ActionSet, priority));
    line("DigitalAction", SIZE(DigitalAction), AT(DigitalAction, state), AT(DigitalAction, time));
    line("AnalogAction", SIZE(AnalogAction), AT(AnalogAction, x), AT(AnalogAction, time));
    line("PoseAction", SIZE(PoseAction), AT(PoseAction, pose));
    line("OriginInfo", SIZE(OriginInfo), AT(OriginInfo, part));
    line("OverlayView", SIZE(OverlayView), AT(OverlayView, texture), AT(OverlayView, bounds));
    line("PropertyRead", SIZE(PropertyRead), AT(PropertyRead, room));
    return answer();
}

#define USE(function, use, type)                                                                                                         \
    extern "C" const char *function##Object(void *address) {                                                                             \
        text.clear();                                                                                                                    \
        use(*static_cast<Object_##type *>(address));                                                                                     \
        return answer();                                                                                                                 \
    }                                                                                                                                    \
    extern "C" const char *function##Table(void *address) {                                                                              \
        text.clear();                                                                                                                    \
        use(*static_cast<Table_##type *>(address));                                                                                      \
        return answer();                                                                                                                 \
    }

USE(system, useSystem, IVRSystem_026)
USE(oldSystem, useOldSystem, IVRSystem_012)
USE(compositor, useCompositor, IVRCompositor_029)
USE(chaperone, useChaperone, IVRChaperone_004)
USE(echo, useEcho, IVRTest)

extern "C" const char *overlayObject(void *address, uint64_t handle) {
    text.clear();
    useOverlay(*static_cast<Object_IVROverlay_029 *>(address), handle);
    return answer();
}

extern "C" const char *overlayTable(void *address, uint64_t handle) {
    text.clear();
    useOverlay(*static_cast<Table_IVROverlay_029 *>(address), handle);
    return answer();
}
