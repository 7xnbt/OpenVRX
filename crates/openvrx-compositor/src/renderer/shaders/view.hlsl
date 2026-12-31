// An eye image as a camera beside the eye would have it, for the VR View, and
// both of them as one.

Texture2D<float4> eye_image : register(t0);
// For one picture of both eyes: what the other eye sees, and how close things
// are along the edge of the first one's image (1 / metres, from its upper to
// its lower end).
Texture2D<float4> other_image : register(t1);
Texture2D<float> closeness : register(t2);
SamplerState eye_sampler : register(s0);

cbuffer View : register(b1) {
    // From directions of the camera to directions of the eye.
    float4x4 eye_from_camera;
    // The camera's window as tangents: left, up, width, height.
    float4 window;
    // The eye's view in the same way.
    float4 view;
    // The target's rectangle: x, y, 1/width, 1/height.
    float4 into;
    // Size of the image in texels.
    float4 texels;

    // The rest is only there for one picture of both eyes.

    // From directions of the eye to those of the other one.
    float4x4 other_from_eye;
    // The other eye's view, as above.
    float4 other_view;
    // Where the other eye is, seen from this one, in metres.  w: how wide the
    // seam is, as a part of the image.
    float4 other_place;
    // How much a new measurement counts, and whether there is none yet.
    float4 measured;
    // Where the images end towards the nose, from top to bottom: this eye's to
    // the right, the other one's to the left.
    float4 ends[8];
    float4 other_begins[8];
};

static const int ROWS = 32;

// Weights of the four texels around a place for a curve that goes through all
// of them (Catmull and Rom's).  Unlike a mixture of the nearest two it doesn't
// blur what falls between them.
float4 weights(float x) {
    float4 w;
    w.x = x * (-0.5 + x * (1.0 - 0.5 * x));
    w.y = 1.0 + x * x * (-2.5 + 1.5 * x);
    w.z = x * (0.5 + x * (2.0 - 1.5 * x));
    w.w = x * x * (-0.5 + 0.5 * x);
    return w;
}

float3 sharp(Texture2D<float4> image, float2 uv) {
    float2 at = uv * texels.xy - 0.5;
    float2 first = floor(at);
    float4 across = weights(at.x - first.x);
    float4 down = weights(at.y - first.y);
    int2 last = int2(texels.xy) - 1;
    float3 sum = 0.0;
    float3 least = 1e9;
    float3 most = 0.0;
    [unroll] for (int y = 0; y < 4; y++) {
        [unroll] for (int x = 0; x < 4; x++) {
            float3 texel = image.Load(int3(clamp(int2(first) + int2(x - 1, y - 1), 0, last), 0)).rgb;
            sum += texel * across[x] * down[y];
            if ((x == 1 || x == 2) && (y == 1 || y == 2)) {
                least = min(least, texel);
                most = max(most, texel);
            }
        }
    }
    // The curve swings past an edge, which would show as a halo.
    return clamp(sum, least, most);
}

// What an image shows at a place.  `right` and `below` go to the places the next
// pixels show.
float3 shown(Texture2D<float4> image, float2 uv, float2 right, float2 below) {
    // Where the image is smaller here than it is, every texel counts.
    float2 steps = clamp(ceil(float2(length(right * texels.xy), length(below * texels.xy)) * 0.75), 1.0, 4.0);
    float3 color = 0.0;
    [branch] if (steps.x * steps.y < 1.5) {
        color = sharp(image, uv);
    } else {
        [loop] for (float y = 0.5; y < steps.y; y += 1.0) {
            [loop] for (float x = 0.5; x < steps.x; x += 1.0) {
                color += image.SampleLevel(eye_sampler, uv + right * (x / steps.x - 0.5) + below * (y / steps.y - 0.5), 0.0).rgb;
            }
        }
        color /= steps.x * steps.y;
    }
    return color;
}

float2 place_in(float4 of, float3 seen) {
    float2 tangents = seen.xy / max(-seen.z, 1e-4);
    return float2(tangents.x - of.x, of.y - tangents.y) / of.zw;
}

// What the pixel's camera looks at, as a direction from the eye.
float3 direction(float2 position) {
    float2 at = (position - into.xy) * into.zw;
    float3 ray = float3(window.x + at.x * window.z, window.y - at.y * window.w, -1.0);
    return mul(eye_from_camera, float4(ray, 0.0)).xyz;
}

float4 camera_view_ps(Full input) : SV_Target {
    float2 uv = place_in(view, direction(input.position.xy));
    return float4(shown(eye_image, uv, ddx(uv), ddy(uv)), 1.0);
}

// One picture of both eyes.  It is this eye's as far as its image goes, so that
// nothing is seen twice; the other eye only adds what lies beyond.  Its place
// is another one, so what is close would be shifted there: how close it is, is
// measured along the edge.

float at_height(float4 table[8], float v) {
    float at = clamp(v * ROWS - 0.5, 0.0, ROWS - 1.0);
    int first = min(int(at), ROWS - 2);
    int next = first + 1;
    return lerp(table[first >> 2][first & 3], table[next >> 2][next & 3], at - first);
}

// Where the other eye sees what this one sees in a direction, when it is this
// close.
float2 place_in_other(float3 seen, float close) {
    float3 from = seen - other_place.xyz * (close * max(-seen.z, 0.3 * length(seen)));
    return place_in(other_view, mul(other_from_eye, float4(from, 0.0)).xyz);
}

// Not quite to the edge: between the places where it was looked whether a
// window fits, a hair of it may be outside.
float inside(float2 uv) {
    return all(uv >= -0.01) && all(uv <= 1.01) ? 1.0 : 0.0;
}

float4 joined_ps(Full input) : SV_Target {
    float3 seen = direction(input.position.xy);
    float2 uv = place_in(view, seen);
    float close = closeness.SampleLevel(eye_sampler, float2(0.5, uv.y), 0.0);
    float2 there = place_in_other(seen, close);
    float2 right = ddx(uv);
    float2 below = ddy(uv);
    float2 there_right = ddx(there);
    float2 there_below = ddy(there);
    float end = at_height(ends, uv.y);
    float other = 1.0;
    if (seen.z < -1e-3 && uv.x < end) {
        float begin = at_height(other_begins, there.y);
        other = smoothstep(end - other_place.w, end, uv.x) * smoothstep(begin, begin + 0.02, there.x);
        // An eye that is turned outwards sees less high up on the far side than
        // the other one does.
        float left_above = min(uv.y, 1.0 - uv.y);
        float more = min(there.y, 1.0 - there.y) - left_above;
        other = max(other, smoothstep(0.0, 0.02, more) * (1.0 - smoothstep(0.0, 0.02, left_above)));
    }
    float3 color = 0.0;
    [branch] if (other < 1.0) {
        color += shown(eye_image, uv, right, below) * (inside(uv) * (1.0 - other));
    }
    [branch] if (other > 0.0) {
        color += shown(other_image, there, there_right, there_below) * (inside(there) * other);
    }
    return float4(color, 1.0);
}

// How close things are along the edge: the distance at which both eyes see the
// same in the strip beside it.  First every guess is tried for every row, each
// in a pixel of its own, so that the card does them side by side; then the best
// one of a row is chosen.
static const uint COLUMNS = 14;
static const uint LINES = 4;
static const int GUESSES = 26;
static const float CLOSEST = 2.5;
static const float USUAL = 0.4;
static const float STRIP = 0.16;

// How far apart both eyes' images are: a column for each guess, a row for each
// row.
Texture2D<float> differences : register(t0);

float3 coarse(Texture2D<float4> image, float2 uv) {
    float2 off = 1.0 / texels.xy;
    float3 sum = image.SampleLevel(eye_sampler, uv + float2(off.x, off.y), 0.0).rgb;
    sum += image.SampleLevel(eye_sampler, uv + float2(-off.x, off.y), 0.0).rgb;
    sum += image.SampleLevel(eye_sampler, uv + float2(off.x, -off.y), 0.0).rgb;
    sum += image.SampleLevel(eye_sampler, uv - float2(off.x, off.y), 0.0).rgb;
    return sqrt(sum * 0.25);
}

float difference_ps(Full input) : SV_Target {
    float close = CLOSEST * floor(input.position.x) / (GUESSES - 1.0);
    float2 found = float2(0.0, 1e-3);
    [loop] for (uint n = 0; n < COLUMNS * LINES; n++) {
        float2 at = float2(n % COLUMNS + 0.5, n / COLUMNS + 0.5) / float2(COLUMNS, LINES);
        float v = (floor(input.position.y) - 0.5 + at.y * 2.0) / ROWS;
        float2 uv = float2(at_height(ends, v) - 0.01 - at.x * STRIP, v);
        float3 seen = float3(view.x + uv.x * view.z, view.y - uv.y * view.w, -1.0);
        float2 there = place_in_other(seen, close);
        float counts = inside(there) * inside(uv);
        float3 apart = abs(coarse(eye_image, uv) - coarse(other_image, there));
        found += float2(dot(apart, 0.333), 1.0) * counts;
    }
    return found.x / found.y;
}

float before_at(int row) {
    return closeness.Load(int3(0, clamp(row, 0, ROWS - 1), 0));
}

float off_by(int guess, int row, float before) {
    float close = CLOSEST * guess / (GUESSES - 1.0);
    return differences.Load(int3(guess, row, 0)) + 0.004 * abs(close - before);
}

float closeness_ps(Full input) : SV_Target {
    int row = int(input.position.y);
    // What the neighbours have found helps where there is nothing to go by.
    float before = measured.y > 0.0 ? USUAL : (before_at(row - 1) + 2.0 * before_at(row) + before_at(row + 1)) * 0.25;
    float sum = 0.0;
    float least = 1e9;
    int best = 0;
    [loop] for (int guess = 0; guess < GUESSES; guess++) {
        float off = off_by(guess, row, before);
        sum += off;
        if (off < least) {
            least = off;
            best = guess;
        }
    }
    // Between two guesses.
    float part = 0.0;
    if (best > 0 && best < GUESSES - 1) {
        float sides[2] = {off_by(best - 1, row, before), off_by(best + 1, row, before)};
        float bend = sides[0] - 2.0 * least + sides[1];
        part = bend > 1e-6 ? clamp(0.5 * (sides[0] - sides[1]) / bend, -0.5, 0.5) : 0.0;
    }
    float close = CLOSEST * (best + part) / (GUESSES - 1.0);
    float clear = saturate((sum / GUESSES - least) / (least + 0.01));
    return lerp(before, close, measured.x * clear);
}
