// A library that the driver needs, in a folder where Linux doesn't look.
extern "C" __attribute__((visibility("default"))) int ovx_helper_number() { return 4711; }
