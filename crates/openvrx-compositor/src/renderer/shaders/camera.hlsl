// The headset's camera: around the viewer as the room is, or on a screen.
//
// For every pixel the direction is looked up in the camera's picture through
// its lens, as `openvrx-core`'s `camera::Lens` does it.  So straight lines are
// straight and angles are the real ones, however much the lens bends them.
//
// The camera isn't where the eye is, and it was somewhere else when it took
// the picture.  So around the viewer the way goes over the room: from the eye
// to a simple shape of it, and from there to where the camera was.

Texture2DArray<float4> picture : register(t0);
SamplerState smooth_sampler : register(s0);

cbuffer Camera : register(b1) {
    // Around the viewer: from the middle of the room's shape, along the axes
    // of the tracking space, to the camera when it took the first row of its
    // picture.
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
    // Around the viewer: the eye as seen from the middle of the room's shape,
    // and how far the wall is from there; 0 when everything is infinitely far
    // away.
    float4 eye;
    // Height of the floor from there, far below when there is none.  From
    // which height on the wall is a dome: 0, or everywhere without a floor.
    // How close to each other floor and wall become one.
    float4 ground;
    // The angle up to which the lens is known.
    float limit;
    // LENS_*
    uint kind;
    // The camera was somewhere else for the last row than for the first.
    uint by_rows;
    float unused;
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

// Where a ray from the eye meets the room: a level floor and a round wall,
// which above the head goes over into a dome.  Relative to the middle of the
// wall, at the height of the head; the last number is 0 for a direction.
float4 met(float3 d) {
    float wall = eye.w;
    if (wall <= 0.0) {
        return float4(d, 0.0);
    }
    // The upright part of the wall.
    float a = max(dot(d.xz, d.xz), 1e-6), b = dot(eye.xz, d.xz), c = dot(eye.xz, eye.xz) - wall * wall;
    float t = (sqrt(max(b * b - a * c, 0.0)) - b) / a;
    if (eye.y + t * d.y > ground.y) {
        // The dome, which is all there is without a floor.
        a = dot(d, d);
        b = dot(eye.xyz, d);
        c = dot(eye.xyz, eye.xyz) - wall * wall;
        t = (sqrt(max(b * b - a * c, 0.0)) - b) / a;
    }
    if (d.y < -1e-5) {
        t = min(t, (ground.x - eye.y) / d.y);
    }
    t = max(t, 0.05);
    // Floor and wall go over into each other: the edge of the real room is
    // somewhere else, and things would break at one here.  How far inside a
    // point of the ray is falls ever faster along it, so from the edge, which
    // is outside, Newton's steps never go too far.
    [unroll] for (int step = 0; step < 2; step++) {
        float3 at = eye.xyz + d * t;
        float3 aside = float3(at.x, max(at.y, 0.0), at.z);
        float away = max(length(aside), 1e-3);
        // How far inside of the wall and above the floor, and how fast that
        // changes.
        float2 left = float2(wall - away, at.y - ground.x);
        float2 change = float2(-dot(aside, d) / away, d.y);
        float both = ground.z - abs(left.x - left.y);
        [branch] if (both > 0.0) {
            float share = both / (2.0 * ground.z);
            float2 nearest = left.x < left.y ? change.xy : change.yx;
            float inside_by = min(left.x, left.y) - both * share * 0.5;
            t = max(t - inside_by / min(lerp(nearest.x, nearest.y, share), -1e-3), 0.05);
        }
    }
    return float4(eye.xyz + d * t, 1.0);
}

// The same for what is seen in a direction from the eye.  A sensor may take
// one row after the other while the head moves: each row is where the camera
// was then.  Which row it is follows from the one it would be in the middle.
float2 placed_by_row(float3 d, out float known) {
    float4 point_there = met(mul((float3x3)room_from_eye, d));
    float3 first = mul(placement, point_there).xyz, last = mul(placement_last, point_there).xyz;
    float2 at = placed(lerp(first, last, 0.5), known);
    [branch] if (by_rows) {
        [unroll] for (int step = 0; step < 2; step++) {
            at = placed(lerp(first, last, saturate(at.y)), known);
        }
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
