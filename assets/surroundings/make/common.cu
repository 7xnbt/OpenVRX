// What all surroundings share: vectors, soft noise, mountains, stars, and the
// kernel that looks into every direction of a picture.
//
// Lengths are metres.  The user stands at the origin, x is to the right, y up
// and -z ahead; the picture is taken from EYE above the ground.  Light is
// linear, 1 is the brightest a screen shows.

typedef unsigned int uint;
#define FN __device__ static
#define PI 3.14159265f
#define EYE 1.6f

FN float3 V(float x, float y, float z) { return make_float3(x, y, z); }
FN float3 V(float a) { return make_float3(a, a, a); }
FN float2 W(float x, float y) { return make_float2(x, y); }
FN float3 operator+(float3 a, float3 b) { return V(a.x + b.x, a.y + b.y, a.z + b.z); }
FN float3 operator-(float3 a, float3 b) { return V(a.x - b.x, a.y - b.y, a.z - b.z); }
FN float3 operator*(float3 a, float3 b) { return V(a.x * b.x, a.y * b.y, a.z * b.z); }
FN float3 operator*(float3 a, float b) { return V(a.x * b, a.y * b, a.z * b); }
FN float2 operator+(float2 a, float2 b) { return W(a.x + b.x, a.y + b.y); }
FN float2 operator-(float2 a, float2 b) { return W(a.x - b.x, a.y - b.y); }
FN float2 operator*(float2 a, float b) { return W(a.x * b, a.y * b); }
FN float dot(float3 a, float3 b) { return a.x * b.x + a.y * b.y + a.z * b.z; }
FN float dot(float2 a, float2 b) { return a.x * b.x + a.y * b.y; }
FN float length(float3 a) { return sqrtf(dot(a, a)); }
FN float length(float2 a) { return sqrtf(dot(a, a)); }
FN float3 normalize(float3 a) { return a * (1.0f / length(a)); }
FN float sat(float x) { return fminf(fmaxf(x, 0.0f), 1.0f); }
FN float mix(float a, float b, float t) { return a + (b - a) * t; }
FN float3 mix(float3 a, float3 b, float t) { return a + (b - a) * t; }
FN float smooth(float a, float b, float x) { x = sat((x - a) / (b - a)); return x * x * (3.0f - 2.0f * x); }
FN float sq(float x) { return x * x; }
FN float gauss(float x, float width) { return expf(-0.5f * sq(x / width)); }
FN float2 turn(float2 p, float a) { float c = cosf(a), s = sinf(a); return W(c * p.x - s * p.y, s * p.x + c * p.y); }

// The colour of an sRGB code such as 0xE8D0A9, in linear light.
FN float3 srgb(uint c) {
    float3 v = V((c >> 16) & 255, (c >> 8) & 255, c & 255) * (1.0f / 255.0f);
    return V(powf(v.x, 2.2f), powf(v.y, 2.2f), powf(v.z, 2.2f));
}

// ---- chance and noise ------------------------------------------------------

FN uint stir(uint x) { x ^= x >> 16; x *= 0x7feb352dU; x ^= x >> 15; x *= 0x846ca68bU; x ^= x >> 16; return x; }
FN uint cell(int x, int y, int seed) { return stir((uint)x + 0x9E3779B9U * stir((uint)y + 0x85EBCA6BU * stir((uint)seed))); }
FN float part(uint h) { return (h & 0xFFFFFFU) * (1.0f / 16777216.0f); }
FN float chance(uint &s) { s = stir(s + 0x9E3779B9U); return part(s); }

// Smooth noise from about -1 to 1.
FN float noise(float2 p, int seed) {
    int ix = (int)floorf(p.x), iy = (int)floorf(p.y);
    float x = p.x - ix, y = p.y - iy, n[4];
    float u = x * x * x * (x * (x * 6.0f - 15.0f) + 10.0f), v = y * y * y * (y * (y * 6.0f - 15.0f) + 10.0f);
    for (int i = 0; i < 4; i++) {
        float t = part(cell(ix + (i & 1), iy + (i >> 1), seed)) * 2.0f * PI;
        n[i] = cosf(t) * (x - (i & 1)) + sinf(t) * (y - (i >> 1));
    }
    return 1.5f * mix(mix(n[0], n[1], u), mix(n[2], n[3], u), v);
}
// The same around the horizon, in the direction `a`: it has no seam behind the user.
FN float around(float a, float fine, int seed) { return noise(W(sinf(a), cosf(a)) * fine, seed); }

// ---- the sky and the horizon -----------------------------------------------

// A corner of an outline that is drawn around the user: where it stands (0 is
// ahead, 90 to the right) and how high above the horizon, in degrees.
struct Corner { float at, high; };

// The outline at `x`; it closes behind the last corner.
FN float outline(const Corner *line, int count, float x) {
    x -= 360.0f * floorf((x - line[0].at) / 360.0f);
    for (int i = 1; i <= count; i++) {
        float2 a = W(line[i - 1].at, line[i - 1].high), b = i < count ? W(line[i].at, line[i].high) : W(line[0].at + 360.0f, line[0].high);
        if (x < b.x) return mix(a.y, b.y, (x - a.x) / (b.x - a.x));
    }
    return line[0].high;
}
// The same with round corners, `r` degrees to each side.
FN float rounded(const Corner *line, int count, float x, float r) {
    float sum = 0.0f;
    for (int i = -2; i <= 2; i++) sum += (3 - abs(i)) * outline(line, count, x + 0.5f * r * i);
    return sum / 9.0f;
}

#define LINE(corners) corners, sizeof(corners) / sizeof(Corner)

// The colours of mountains: of flanks that face the light, which comes from the
// direction `from`, of the others, and of the haze.
struct Slopes { float3 light, dark, air; float from; };

// A row of mountains with such an outline in front of `behind`, seen in the
// direction `a` at `rise`, in degrees.  `far` of their colour is haze, and all
// of it at their foot, `deep` degrees high.  Their edge is `soft` degrees wide:
// that is for their picture in water.
FN float3 mountains(float3 behind, const Corner *line, int count, Slopes s, float a, float rise, float far, float deep, float soft) {
    if (rise > 20.0f) return behind;
    float x = a + 0.7f * around(a * PI / 180.0f, 5.0f, 3), top = rounded(line, count, x, 0.7f), cover = smooth(soft, -soft, rise - top);
    if (cover <= 0.0f) return behind;
    // Ridges come down from the summits, leaning to the left, and end in the haze.
    float down = fmaxf(top - rise, 0.0f), at = x + 0.55f * down, wide = 0.8f + 0.35f * down;
    float slope = (rounded(line, count, at + wide, wide) - rounded(line, count, at - wide, wide)) / (2.0f * wide);
    float3 c = mix(s.dark, s.light, sat(0.5f + 1.5f * slope * sinf((a - s.from) * PI / 180.0f)));
    return mix(behind, mix(c, s.air, 1.0f - (1.0f - far) * (1.0f - expf(-fmaxf(rise, 0.0f) / deep))), cover);
}

// `count` soft stars above the horizon; few are bright.
FN float3 stars(float3 d, int count, int seed) {
    float3 sum = V(0.0f);
    if (d.y < 0.0f) return sum;
    for (int i = 0; i < count; i++) {
        uint s = cell(i, 0, seed);
        float y = chance(s), a = chance(s) * 2.0f * PI, r = sqrtf(1.0f - y * y), bright = chance(s), warm = chance(s);
        float3 off = d - V(r * sinf(a), y, -r * cosf(a));
        float k = dot(off, off), wide = 0.0007f + 0.0005f * sq(bright);
        if (k > sq(5.0f * wide)) continue;
        sum = sum + mix(V(0.82f, 0.92f, 1.0f), V(1.0f, 0.93f, 0.82f), warm) * ((0.10f + 0.75f * sq(sq(bright))) * expf(-0.5f * k / sq(wide)) * smooth(0.03f, 0.25f, y));
    }
    return sum;
}

// ---- the picture -----------------------------------------------------------

FN float3 see(float3 d);

extern "C" __global__ void render(float *out, long wide, long high, long row, long rows, long fine) {
    long x = blockIdx.x * blockDim.x + threadIdx.x, y = blockIdx.y * blockDim.y + threadIdx.y;
    if (x >= wide || y >= rows) return;
    float3 sum = V(0.0f);
    for (int j = 0; j < fine; j++) for (int i = 0; i < fine; i++) {
        float lon = ((x + (i + 0.5f) / fine) / wide - 0.5f) * 2.0f * PI, lat = (0.5f - (y + row + (j + 0.5f) / fine) / high) * PI;
        float3 c = see(V(sinf(lon) * cosf(lat), sinf(lat), -cosf(lon) * cosf(lat)));
        // Not brighter than a screen shows, or edges would have steps.
        sum = sum + V(fminf(c.x, 1.5f), fminf(c.y, 1.5f), fminf(c.z, 1.5f));
    }
    float *o = out + 3 * (y * wide + x), k = 1.0f / (fine * fine);
    o[0] = sum.x * k; o[1] = sum.y * k; o[2] = sum.z * k;
}
