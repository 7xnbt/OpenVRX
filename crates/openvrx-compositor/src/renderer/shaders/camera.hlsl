// The headset's camera: around the viewer as the room is, or on a screen.
//
// For every pixel the direction is looked up in the camera's picture through
// its lens, as `openvrx-core`'s `camera::Lens` does it.  So straight lines are
// straight and angles are the real ones, however much the lens bends them.

Texture2DArray<float4> picture : register(t0);
SamplerState smooth_sampler : register(s0);

cbuffer Camera : register(b1) {
    // Around the viewer: the turn from this eye's directions to the camera's
    // when it took the first row of its picture.
    // On a screen: from the screen's space to the tracking space.
    float4x4 placement;
    // Around the viewer: the same for the last row.
    float4x4 placement_last;
    // The camera's part of the image: u0, v0, u1, v1.
    float4 bounds;
    // Focal length and centre, as parts of the camera's picture.
    float4 lens;
    // The numbers of a fisheye lens.
    float4 bend;
    // Screens: edges of the view they show, as tangents: left, right, up,
    // down.
    float4 edges;
    // Screens: width and height in metres.  Size of the image in texels.
    float4 sizes;
    // Multiplied with and added to the light, saturation, opacity.
    float4 tone;
    // The angle up to which the lens is known.
    float limit;
    // LENS_*
    uint kind;
    float2 unused;
};

static const uint LENS_UNKNOWN = 0;      // show the picture as it is
static const uint LENS_FISHEYE = 2;      // the others are straight
// Over this part of the picture its edge fades away.
static const float FADE = 0.02;

// Where a direction is in the camera's picture (0..1 of it), and how much of
// it is to be seen there.
float2 placed(float3 d, out float known) {
    float aside = length(d.xy);
    float angle = atan2(aside, -d.z);
    float t = angle * angle;
    float radius = kind == LENS_FISHEYE ? angle * (1.0 + t * (bend.x + t * (bend.y + t * (bend.z + t * bend.w)))) : aside / max(-d.z, 1e-4);
    known = saturate((limit - angle) / 0.02);
    return lens.zw + lens.xy * float2(d.x, -d.y) * (radius / max(aside, 1e-6));
}

// The same for a direction from the eye.  A sensor may take one row after the
// other while the head turns: each row is where the camera was then.  Which
// row it is follows from the one it would be in the middle.
float2 placed_by_row(float3 d, out float known) {
    float3 first = mul((float3x3)placement, d), last = mul((float3x3)placement_last, d);
    float2 at = placed(lerp(first, last, 0.5), known);
    [unroll] for (int step = 0; step < 2; step++) {
        at = placed(lerp(first, last, saturate(at.y)), known);
    }
    return at;
}

float3 texel(float2 uv, float2 low, float2 high) {
    return picture.SampleLevel(smooth_sampler, float3(clamp(uv, low, high), 0.0), 0.0).rgb;
}

// The image at a place where a texel covers more than a pixel, as it does
// nearly everywhere: through a curve (Catmull and Rom's) over sixteen texels
// instead of straight between four, which would show them as squares.
float3 curved(float2 uv, float2 low, float2 high) {
    float2 size = sizes.zw;
    float2 at = uv * size - 0.5;
    float2 whole = floor(at);
    float2 f = at - whole;
    float2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    float2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    float2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    float2 w3 = f * f * (-0.5 + 0.5 * f);
    float2 w12 = w1 + w2;
    float2 p0 = (whole - 0.5) / size;
    float2 p12 = (whole + 0.5 + w2 / w12) / size;
    float2 p3 = (whole + 2.5) / size;
    float3 sum = texel(float2(p0.x, p0.y), low, high) * (w0.x * w0.y)
        + texel(float2(p12.x, p0.y), low, high) * (w12.x * w0.y)
        + texel(float2(p3.x, p0.y), low, high) * (w3.x * w0.y)
        + texel(float2(p0.x, p12.y), low, high) * (w0.x * w12.y)
        + texel(float2(p12.x, p12.y), low, high) * (w12.x * w12.y)
        + texel(float2(p3.x, p12.y), low, high) * (w3.x * w12.y)
        + texel(float2(p0.x, p3.y), low, high) * (w0.x * w3.y)
        + texel(float2(p12.x, p3.y), low, high) * (w12.x * w3.y)
        + texel(float2(p3.x, p3.y), low, high) * (w3.x * w3.y);
    // The curve overshoots at hard edges: never beyond the texels around.
    float2 a = (whole + 0.5) / size, b = (whole + 1.5) / size;
    float3 c0 = texel(a, low, high), c1 = texel(float2(b.x, a.y), low, high);
    float3 c2 = texel(float2(a.x, b.y), low, high), c3 = texel(b, low, high);
    return clamp(sum, min(min(c0, c1), min(c2, c3)), max(max(c0, c1), max(c2, c3)));
}

// The light at a place of the camera's picture.  `dx`, `dy`: how far a pixel
// goes in it.
float3 light(float2 at, float2 dx, float2 dy) {
    float2 span = bounds.zw - bounds.xy;
    // The other camera's picture is right beside this one.
    float2 inset = 0.5 / sizes.zw;
    float2 low = bounds.xy + inset, high = bounds.zw - inset;
    float2 uv = bounds.xy + at * span;
    dx *= span;
    dy *= span;
    float2 footprint = float2(length(dx * sizes.zw), length(dy * sizes.zw));
    float3 sum = 0.0;
    if (max(footprint.x, footprint.y) <= 1.3) {
        sum = curved(uv, low, high);
    } else {
        float2 steps = clamp(ceil(footprint), 1.0, 6.0);
        [loop] for (float y = 0.5; y < steps.y; y += 1.0) {
            [loop] for (float x = 0.5; x < steps.x; x += 1.0) {
                sum += texel(uv + dx * (x / steps.x - 0.5) + dy * (y / steps.y - 0.5), low, high);
            }
        }
        sum /= steps.x * steps.y;
    }
    return sum;
}

float4 finished(float3 c, float cover) {
    float grey = dot(c, float3(0.2126, 0.7152, 0.0722));
    c = max(lerp(grey.xxx, c, tone.z), 0.0) * tone.x + tone.y;
    return float4(max(c, 0.0), 1.0) * (cover * tone.w);
}

// How much of a pixel is inside 0..1, given how far one pixel goes.
float inside(float2 at, float2 dx, float2 dy) {
    float2 pixel = float2(length(float2(dx.x, dy.x)), length(float2(dx.y, dy.y)));
    float2 edge = saturate(min(at, 1.0 - at) / max(pixel, 1e-7) + 0.5);
    return edge.x * edge.y;
}

// --- Around the viewer.

float4 camera_ps(Full input) : SV_Target {
    float known;
    float2 at = placed_by_row(view_ray(input.position.xy), known);
    float2 dx = ddx(at), dy = ddy(at);
    float2 edge = saturate(min(at, 1.0 - at) / FADE);
    float cover = known * edge.x * edge.y;
    if (cover <= 0.0) {
        discard;
    }
    return finished(light(at, dx, dy), cover);
}

// --- On a screen.

struct Screen {
    float4 position : SV_Position;
    // Place on the screen, 0..1 from its upper left.
    float2 at : TEXCOORD0;
};

Screen camera_screen_vs(uint id : SV_VertexID) {
    float2 at = float2(id >> 1, 1.0 - (id & 1));
    float4 middle = mul(clip_from_room, mul(placement, float4(0.0, 0.0, 0.0, 1.0)));
    // A little larger than the screen, so that its edges can be smoothed.
    float margin = 3.0 * max(middle.w, 0.05) * (fov.y - fov.x) * extent.z;
    at += (at * 2.0 - 1.0) * min(margin / sizes.xy, 0.25);
    Screen output;
    output.position = mul(clip_from_room, mul(placement, float4((at.x - 0.5) * sizes.x, (0.5 - at.y) * sizes.y, 0.0, 1.0)));
    output.at = at;
    return output;
}

float4 camera_screen_ps(Screen input) : SV_Target {
    float cover = inside(input.at, ddx(input.at), ddy(input.at));
    float2 at = input.at;
    if (kind != LENS_UNKNOWN) {
        float known;
        at = placed(float3(lerp(edges.x, edges.y, input.at.x), lerp(edges.z, edges.w, input.at.y), -1.0), known);
    }
    float2 dx = ddx(at), dy = ddy(at);
    if (cover <= 0.0) {
        discard;
    }
    return finished(light(at, dx, dy), cover);
}
