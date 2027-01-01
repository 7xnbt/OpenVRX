// A driver for the tests of openvrx-drivers, in C++: only a C++ compiler can
// say how C++ passes objects and structures around.  The driver in Rust next
// to it would agree with a mistake that OpenVRX makes, too.
//
// What it needs of the interfaces is declared here in our own words.  Names,
// order and layout are facts of the public interface; on Linux it packs the
// structure of an event to 4 bytes.
//
// It writes lines to the driver's log, which tests/cpp.rs reads.

#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <thread>

#define EXPORT extern "C" __attribute__((visibility("default")))

#ifdef NEEDS_HELPER
extern "C" int ovx_helper_number();
#endif

// ---------------------------------------------------------------- structures

struct Quaternion { double w, x, y, z; };
struct Matrix34 { float m[3][4]; };
struct Rectangle { float topLeft[2], bottomRight[2]; };

struct Pose {
    double timeOffset;
    Quaternion worldFromDriver;
    double worldFromDriverPlace[3];
    Quaternion driverFromHead;
    double driverFromHeadPlace[3];
    double position[3], velocity[3], acceleration[3];
    Quaternion rotation;
    double angularVelocity[3], angularAcceleration[3];
    int32_t result;
    bool valid, drifts, headModel, connected;
};

struct TrackedPose {
    Matrix34 matrix;
    float velocity[3], angularVelocity[3];
    int32_t result;
    bool valid, connected;
};

struct Vibration { uint64_t container, component; float seconds, frequency, amplitude; };

union EventData {
    Vibration vibration;
    uint32_t state;
    uint64_t room[6];
};

#pragma pack(push, 4)
struct Event {
    uint32_t type, device;
    float age;
    EventData data;
};
#pragma pack(pop)

struct Distortion { float red[2], green[2], blue[2]; };
struct Bone { float position[4]; float orientation[4]; };

struct EyeGaze { bool active, valid, tracked; float origin[3], target[3]; };

struct PropertyRead { int32_t property; void *buffer; uint32_t size, tag, needed; int32_t error; };
struct PropertyWrite { int32_t property, change, setError; void *buffer; uint32_t size, tag; int32_t error; };

struct PathRead { uint64_t path; void *buffer; uint32_t size, tag, needed; int32_t error; const char *name; };
struct PathWrite {
    uint64_t path;
    int32_t change, setError;
    void *buffer;
    uint32_t size, tag;
    int32_t error;
    const char *name;
    bool postEvents, changed;
};

struct TextureSetDescription { uint32_t width, height, format, samples; };
struct TextureSet { uint64_t textures[3]; uint32_t flags; };
struct Layer { uint64_t texture, depth; float bounds[4]; float projection[4][4]; Matrix34 headPose; };
struct Layer9 { uint64_t texture, depth; float bounds[4]; float projection[4][4]; Matrix34 headPose; float prediction; };
struct Throttling { uint32_t framesToThrottle, moreFramesToPredict; };
struct FrameTiming { uint32_t size, presents, mispresented, dropped, flags; };
struct Picture { uint64_t texture; int32_t vsync; uint64_t frame; double when; };

// A structure of 8 bytes comes back in a register.
struct Capabilities { uint64_t mask; };

// ---------------------------------------------------- what the driver calls

struct DeviceDriver;

struct Context {
    virtual void *GetGenericInterface(const char *name, int32_t *error) = 0;
    virtual uint64_t GetDriverHandle() = 0;
};

struct ServerHost6 {
    virtual bool TrackedDeviceAdded(const char *serial, int32_t kind, DeviceDriver *device) = 0;
    virtual void TrackedDevicePoseUpdated(uint32_t device, const Pose &pose, uint32_t size) = 0;
    virtual void VsyncEvent(double offset) = 0;
    virtual void VendorSpecificEvent(uint32_t device, int32_t type, const EventData &data, double offset) = 0;
    virtual bool IsExiting() = 0;
    virtual bool PollNextEvent(Event *event, uint32_t size) = 0;
    virtual void GetRawTrackedDevicePoses(float ahead, TrackedPose *poses, uint32_t count) = 0;
    virtual void RequestRestart(const char *reason, const char *program, const char *arguments, const char *folder) = 0;
    virtual uint32_t GetFrameTimings(void *timings, uint32_t count) = 0;
    virtual void SetDisplayEyeToHead(uint32_t device, const Matrix34 &left, const Matrix34 &right) = 0;
    virtual void SetDisplayProjectionRaw(uint32_t device, const Rectangle &left, const Rectangle &right) = 0;
    virtual void SetRecommendedRenderTargetSize(uint32_t device, uint32_t width, uint32_t height) = 0;
};

struct ServerHost5 {
    virtual bool TrackedDeviceAdded(const char *serial, int32_t kind, DeviceDriver *device) = 0;
    virtual void TrackedDevicePoseUpdated(uint32_t device, const Pose &pose, uint32_t size) = 0;
    virtual void VsyncEvent(double offset) = 0;
    virtual void VendorSpecificEvent(uint32_t device, int32_t type, const EventData &data, double offset) = 0;
    virtual bool IsExiting() = 0;
    virtual bool PollNextEvent(Event *event, uint32_t size) = 0;
    virtual void GetRawTrackedDevicePoses(float ahead, TrackedPose *poses, uint32_t count) = 0;
    // Here the matrices themselves are the arguments.
    virtual void TrackedDeviceDisplayTransformUpdated(uint32_t device, Matrix34 left, Matrix34 right) = 0;
};

struct Properties {
    virtual int32_t ReadPropertyBatch(uint64_t container, PropertyRead *batch, uint32_t count) = 0;
    virtual int32_t WritePropertyBatch(uint64_t container, PropertyWrite *batch, uint32_t count) = 0;
    virtual const char *GetPropErrorNameFromEnum(int32_t error) = 0;
    virtual uint64_t TrackedDeviceToPropertyContainer(uint32_t device) = 0;
};

struct Settings {
    virtual const char *GetSettingsErrorNameFromEnum(int32_t error) = 0;
    virtual void SetBool(const char *section, const char *key, bool value, int32_t *error) = 0;
    virtual void SetInt32(const char *section, const char *key, int32_t value, int32_t *error) = 0;
    virtual void SetFloat(const char *section, const char *key, float value, int32_t *error) = 0;
    virtual void SetString(const char *section, const char *key, const char *value, int32_t *error) = 0;
    virtual bool GetBool(const char *section, const char *key, int32_t *error) = 0;
    virtual int32_t GetInt32(const char *section, const char *key, int32_t *error) = 0;
    virtual float GetFloat(const char *section, const char *key, int32_t *error) = 0;
    virtual void GetString(const char *section, const char *key, char *value, uint32_t size, int32_t *error) = 0;
};

struct Input {
    virtual int32_t CreateBooleanComponent(uint64_t container, const char *name, uint64_t *handle) = 0;
    virtual int32_t UpdateBooleanComponent(uint64_t component, bool value, double offset) = 0;
    virtual int32_t CreateScalarComponent(uint64_t container, const char *name, uint64_t *handle, int32_t type, int32_t units) = 0;
    virtual int32_t UpdateScalarComponent(uint64_t component, float value, double offset) = 0;
    virtual int32_t CreateHapticComponent(uint64_t container, const char *name, uint64_t *handle) = 0;
    virtual int32_t CreateSkeletonComponent(uint64_t container, const char *name, const char *skeleton, const char *base, int32_t tracking,
                                            const Bone *limits, uint32_t count, uint64_t *handle) = 0;
    virtual int32_t UpdateSkeletonComponent(uint64_t component, int32_t range, const Bone *bones, uint32_t count) = 0;
    virtual int32_t CreatePoseComponent(uint64_t container, const char *name, uint64_t *handle) = 0;
    virtual int32_t UpdatePoseComponent(uint64_t component, const Matrix34 *offset, double when) = 0;
};

struct Log { virtual void Line(const char *text) = 0; };

// The interface that no header describes: 50 functions, then these.
template <int N> struct Unknown : Unknown<N - 1> { virtual uintptr_t Nothing(int (*)[N]) = 0; };
template <> struct Unknown<0> {};
struct Internal : Unknown<50> {
    virtual bool HasCapability(uint32_t bit, int32_t set, bool otherwise) = 0;
    virtual bool SetCapabilities(int32_t set, const Capabilities &capabilities) = 0;
    virtual Capabilities GetCapabilities(int32_t set) = 0;
};

// ----------------------------------------------- what the driver implements

struct Provider {
    virtual int32_t Init(Context *context) = 0;
    virtual void Cleanup() = 0;
    virtual const char *const *GetInterfaceVersions() = 0;
    virtual void RunFrame() = 0;
    virtual bool ShouldBlockStandbyMode() = 0;
    virtual void EnterStandby() = 0;
    virtual void LeaveStandby() = 0;
};

struct DeviceDriver {
    virtual int32_t Activate(uint32_t index) = 0;
    virtual void Deactivate() = 0;
    virtual void EnterStandby() = 0;
    virtual void *GetComponent(const char *name) = 0;
    virtual void DebugRequest(const char *request, char *answer, uint32_t size) = 0;
    virtual Pose GetPose() = 0;
};

struct Display {
    virtual void GetWindowBounds(int32_t *x, int32_t *y, uint32_t *width, uint32_t *height) = 0;
    virtual bool IsDisplayOnDesktop() = 0;
    virtual bool IsDisplayRealDisplay() = 0;
    virtual void GetRecommendedRenderTargetSize(uint32_t *width, uint32_t *height) = 0;
    virtual void GetEyeOutputViewport(int32_t eye, uint32_t *x, uint32_t *y, uint32_t *width, uint32_t *height) = 0;
    virtual void GetProjectionRaw(int32_t eye, float *left, float *right, float *top, float *bottom) = 0;
    virtual Distortion ComputeDistortion(int32_t eye, float u, float v) = 0;
    virtual bool ComputeInverseDistortion(float *result, int32_t eye, uint32_t channel, float u, float v) = 0;
};

// --------------------------------------------------------------- the driver

static ServerHost6 *host;
static ServerHost5 *olderHost;
static Properties *properties;
static Settings *settings;
static Input *input;
static Log *driverLog;
static Internal *internal;

__attribute__((format(printf, 1, 2))) static void say(const char *format, ...) {
    char line[512];
    va_list arguments;
    va_start(arguments, format);
    vsnprintf(line, sizeof line, format, arguments);
    va_end(arguments);
    driverLog->Line(line);
}

static void check(const char *what, bool right) { say("%s: %s", right ? "ok" : "wrong", what); }

template <typename T> static int32_t setProperty(uint64_t container, int32_t property, uint32_t tag, T value) {
    PropertyWrite write = {property, 0, 0, &value, sizeof value, tag, -1};
    int32_t error = properties->WritePropertyBatch(container, &write, 1);
    return error ? error : write.error;
}

static const uint32_t NOWHERE = 0xFFFFFFFF;

/// A device.  It has a destructor and other things of C++ that must not get
/// in the way.
struct Device : DeviceDriver {
    std::atomic<uint32_t> index{NOWHERE};
    virtual ~Device() = default;

    int32_t Activate(uint32_t given) override {
        index = given;
        started(properties->TrackedDeviceToPropertyContainer(given));
        return 0;
    }
    void Deactivate() override { index = NOWHERE; }
    void EnterStandby() override {}
    void *GetComponent(const char *) override { return nullptr; }
    void DebugRequest(const char *request, char *answer, uint32_t size) override { snprintf(answer, size, "%s, you say", request); }

    virtual void started(uint64_t container) = 0;

    void sendPose() {
        if (index != NOWHERE) host->TrackedDevicePoseUpdated(index, GetPose(), sizeof(Pose));
    }

    static Pose somewhere(double x, double y, double z) {
        Pose pose = {};
        pose.worldFromDriver.w = pose.driverFromHead.w = pose.rotation.w = 1;
        pose.position[0] = x, pose.position[1] = y, pose.position[2] = z;
        pose.result = 200;
        pose.valid = pose.connected = true;
        return pose;
    }
};

#ifdef SHOWS_ITSELF
/// What a headset has whose driver shows the pictures itself.  Nobody may
/// call it on Linux yet.
struct ShowsItself {
    virtual void Function0() { say("wrong: a function of %s was called", SHOWS_ITSELF); }
    virtual void Function1() { Function0(); }
    virtual void Function2() { Function0(); }
    virtual void Function3() { Function0(); }
    virtual void Function4() { Function0(); }
    virtual void Function5() { Function0(); }
    virtual void Function6() { Function0(); }
    virtual void Function7() { Function0(); }
};
static ShowsItself showsItself;
#endif

/// The display isn't the first thing in the object, so its functions get
/// another address than those of the device.
struct Headset : Device, Display {
    void started(uint64_t container) override {
        // What the lenses don't show: a triangle for each eye, from the lower
        // left corner, of which the right eye's is larger.
        for (int32_t eye = 0; eye < 2; eye++) {
            float size = eye ? 0.5f : 0.25f;
            float corners[3][2] = {{0, 0}, {size, 0}, {0, size}};
            PropertyWrite write = {5100 + eye, 0, 0, corners, sizeof corners, 30, -1};
            check("its hidden area", properties->WritePropertyBatch(container, &write, 1) == 0 && write.error == 0);
        }
        check("its frequency", setProperty(container, 2002, 1, 72.0f) == 0);
        check("its pupil distance", setProperty(container, 2003, 1, 0.06f) == 0);
        // Version 6 has references, version 5 the matrices themselves.
        Matrix34 left = {{{1, 0, 0, -0.5f}, {0, 1, 0, 0}, {0, 0, 1, 0}}}, right = left;
        host->SetDisplayEyeToHead(index, left, right);
        left = {{{1, 0, 0, -0.031f}, {0, 1, 0, 0.002f}, {0, 0, 1, 0.003f}}};
        right = {{{1, 0, 0, 0.034f}, {0, 1, 0, 0.005f}, {0, 0, 1, 0.006f}}};
        olderHost->TrackedDeviceDisplayTransformUpdated(index, left, right);
        host->SetRecommendedRenderTargetSize(index, 1234, 1357);
    }
    void *GetComponent(const char *name) override {
#ifdef SHOWS_ITSELF
        if (!strcmp(name, SHOWS_ITSELF)) return &showsItself;
#endif
        return strcmp(name, "IVRDisplayComponent_003") ? nullptr : static_cast<Display *>(this);
    }
    Pose GetPose() override { return somewhere(0.25, 1.75, -0.5); }

    void GetWindowBounds(int32_t *x, int32_t *y, uint32_t *width, uint32_t *height) override { *x = -7, *y = 8, *width = 2000, *height = 1000; }
    bool IsDisplayOnDesktop() override { return false; }
    bool IsDisplayRealDisplay() override { return true; }
    void GetRecommendedRenderTargetSize(uint32_t *width, uint32_t *height) override { *width = 1000, *height = 1000; }
    void GetEyeOutputViewport(int32_t eye, uint32_t *x, uint32_t *y, uint32_t *width, uint32_t *height) override {
        *x = eye ? 1000 : 0, *y = 0, *width = 1000, *height = 1000;
    }
    void GetProjectionRaw(int32_t eye, float *left, float *right, float *top, float *bottom) override {
        *left = eye ? -0.9f : -1.2f, *right = eye ? 1.2f : 0.9f, *top = -1.1f, *bottom = 1.0f;
    }
    Distortion ComputeDistortion(int32_t eye, float u, float v) override {
        float aside = eye ? 0.125f : 0;
        return {{u + aside, v}, {u * 0.95f + aside, v * 0.95f}, {u * 0.9f + aside, v * 0.9f}};
    }
    bool ComputeInverseDistortion(float *, int32_t, uint32_t, float, float) override { return false; }
};

struct Controller : Device {
    uint64_t button = 0, trigger = 0, motor = 0, tip = 0, own = 0;

    void started(uint64_t container) override {
        own = container;
        check("its hand", setProperty(container, 3007, 2, int32_t(2)) == 0);
        check("a button", input->CreateBooleanComponent(container, "/input/a/click", &button) == 0);
        check("a trigger", input->CreateScalarComponent(container, "/input/trigger/value", &trigger, 0, 0) == 0);
        check("a motor", input->CreateHapticComponent(container, "/output/haptic", &motor) == 0);
        check("a place", input->CreatePoseComponent(container, "/pose/tip", &tip) == 0);
        check("pressing it", input->UpdateBooleanComponent(button, true, -0.001) == 0);
        check("pulling it", input->UpdateScalarComponent(trigger, 0.75f, -0.001) == 0);
        Matrix34 offset = {{{1, 0, 0, 0.01f}, {0, 1, 0, 0.02f}, {0, 0, 1, 0.03f}}};
        check("placing it", input->UpdatePoseComponent(tip, &offset, 0) == 0);
        EventData data = {};
        for (int n = 0; n < 6; n++) data.room[n] = 0x1111111111111111u * (n + 1);
        host->VendorSpecificEvent(index, 10042, data, 0);
    }
    Pose GetPose() override {
        Pose pose = somewhere(1, 2, 3);
        pose.velocity[1] = 0.5;
        pose.angularVelocity[2] = 1.5;
        // A quarter turn about y.
        pose.rotation = {0.70710678118654752, 0, 0.70710678118654752, 0};
        return pose;
    }
};

static Headset headset;
static Controller controller;

struct TheProvider : Provider {
    std::atomic<bool> ending{false};
    std::thread poses;

    template <typename T> static bool find(Context *context, const char *name, T *&place) {
        int32_t error = -1;
        place = static_cast<T *>(context->GetGenericInterface(name, &error));
        return place && error == 0;
    }

    int32_t Init(Context *context) override {
        if (!find(context, "IVRDriverLog_001", driverLog)) return 105;
        if (!find(context, "IVRServerDriverHost_006", host) || !find(context, "IVRServerDriverHost_005", olderHost) ||
            !find(context, "IVRProperties_001", properties) || !find(context, "IVRSettings_003", settings) ||
            !find(context, "IVRDriverInput_004", input) || !find(context, "IVRServerInternal_XXX", internal)) {
            say("wrong: an interface is missing");
            return 105;
        }
        int32_t error = 0;
        check("nobody has this interface", !context->GetGenericInterface("IVRNothing_001", &error) && error == 105);
        layouts();
        lookAtSettings();
        lookAtCapabilities();
        char name[64] = {};
        PropertyRead read = {1000, name, sizeof name, 0, 0, -1};
        check("its own name", properties->ReadPropertyBatch(context->GetDriverHandle(), &read, 1) == 0 && !strcmp(name, "cpp") && read.tag == 5 &&
                                  read.needed == 4 && read.error == 0);
#ifdef NEEDS_HELPER
        say("the helper says %d", ovx_helper_number());
#endif
        check("the headset", host->TrackedDeviceAdded("cpp-headset", 1, &headset));
        check("the controller", host->TrackedDeviceAdded("cpp-controller", 2, &controller));
        poses = std::thread([this] {
            while (!ending) {
                headset.sendPose();
                controller.sendPose();
                std::this_thread::sleep_for(std::chrono::milliseconds(2));
            }
        });
        return 0;
    }

    static void lookAtSettings() {
        const char *section = "driver_cpp";
        int32_t error = -1;
        settings->SetFloat(section, "float", 0.375f, &error);
        check("a float is set", error == 0);
        check("and is that", settings->GetFloat(section, "float", &error) == 0.375f && error == 0);
        settings->SetInt32(section, "number", -4711, &error);
        check("a number", settings->GetInt32(section, "number", &error) == -4711 && error == 0);
        settings->SetBool(section, "yes", true, &error);
        check("a yes", settings->GetBool(section, "yes", &error) && error == 0);
        settings->SetBool(section, "yes", false, &error);
        check("a no", !settings->GetBool(section, "yes", &error) && error == 0);
        char text[16] = {};
        settings->SetString(section, "text", "good day", &error);
        settings->GetString(section, "text", text, sizeof text, &error);
        check("a text", !strcmp(text, "good day") && error == 0);
    }

    static void lookAtCapabilities() {
        Capabilities some = {(uint64_t(1) << 45) | 1};
        check("the first time it is another one", internal->SetCapabilities(2, some));
        check("the second time it is not", !internal->SetCapabilities(2, some));
        check("capabilities come back in a register", internal->GetCapabilities(2).mask == some.mask);
        check("a bit that is on", internal->HasCapability(45, 2, false));
        check("a bit that is off", !internal->HasCapability(46, 2, true));
    }

    static void layouts() {
#define SIZE(type) say("size " #type " %zu", sizeof(type))
#define PLACE(type, field) say("place " #type " " #field " %zu", offsetof(type, field))
        SIZE(Pose); PLACE(Pose, worldFromDriver); PLACE(Pose, driverFromHead); PLACE(Pose, position); PLACE(Pose, rotation);
        PLACE(Pose, angularAcceleration); PLACE(Pose, result); PLACE(Pose, valid); PLACE(Pose, connected);
        SIZE(TrackedPose); PLACE(TrackedPose, velocity); PLACE(TrackedPose, result); PLACE(TrackedPose, connected);
        SIZE(EventData); SIZE(Event); PLACE(Event, device); PLACE(Event, age); PLACE(Event, data);
        SIZE(Distortion); PLACE(Distortion, blue);
        SIZE(Rectangle); PLACE(Rectangle, bottomRight);
        SIZE(Bone); PLACE(Bone, orientation);
        SIZE(EyeGaze); PLACE(EyeGaze, origin); PLACE(EyeGaze, target);
        SIZE(PropertyRead); PLACE(PropertyRead, buffer); PLACE(PropertyRead, error);
        SIZE(PropertyWrite); PLACE(PropertyWrite, buffer); PLACE(PropertyWrite, error);
        SIZE(PathRead); PLACE(PathRead, name);
        SIZE(PathWrite); PLACE(PathWrite, buffer); PLACE(PathWrite, name); PLACE(PathWrite, changed);
        SIZE(TextureSetDescription); SIZE(TextureSet); PLACE(TextureSet, flags);
        SIZE(Layer); PLACE(Layer, headPose);
        SIZE(Layer9); PLACE(Layer9, prediction);
        SIZE(Throttling); SIZE(FrameTiming);
        SIZE(Picture); PLACE(Picture, frame); PLACE(Picture, when);
#undef SIZE
#undef PLACE
    }

    void Cleanup() override {
        ending = true;
        if (poses.joinable()) poses.join();
        say("Cleanup");
    }

    const char *const *GetInterfaceVersions() override {
        static const char *const list[] = {"IServerTrackedDeviceProvider_004", "ITrackedDeviceServerDriver_005", nullptr};
        return list;
    }

    void RunFrame() override {
        // What comes after the event must stay as it is.
        struct { Event event; uint8_t after[32]; } place;
        memset(&place, 0xAB, sizeof place);
        while (host->PollNextEvent(&place.event, sizeof place.event)) {
            const Event &event = place.event;
            bool whole = true;
            for (uint8_t byte : place.after) whole = whole && byte == 0xAB;
            if (!whole) say("wrong: an event is longer than it should be");
            if (!(event.age >= 0 && event.age < 60)) say("wrong: event %u is %f seconds old", event.type, double(event.age));
            if (event.type == 1700) {
                const Vibration vibration = event.data.vibration;
                say("vibrate %s %s %g %g %g", vibration.container == controller.own ? "controller" : "nobody",
                    vibration.component == controller.motor ? "motor" : "nothing", vibration.seconds, vibration.frequency, vibration.amplitude);
                TrackedPose all[3] = {};
                host->GetRawTrackedDevicePoses(0.0f, all, 3);
                const TrackedPose &its = all[controller.index];
                say("seen at %.1f %.1f %.1f result %d valid %d connected %d", its.matrix.m[0][3], its.matrix.m[1][3], its.matrix.m[2][3], its.result,
                    its.valid, its.connected);
            } else if (event.type == 900) {
                say("state %u", event.data.state);
            }
        }
        host->VsyncEvent(-0.001);
    }

    bool ShouldBlockStandbyMode() override { return false; }
    void EnterStandby() override { say("EnterStandby"); }
    void LeaveStandby() override {}
};

static TheProvider provider;

EXPORT void *HmdDriverFactory(const char *name, int32_t *error) {
    if (name && !strcmp(name, "IServerTrackedDeviceProvider_004")) return static_cast<Provider *>(&provider);
    if (error) *error = 105;
    return nullptr;
}

/// The controller, for the one function that hosts don't call by themselves.
EXPORT void *ovx_controller() { return static_cast<DeviceDriver *>(&controller); }
