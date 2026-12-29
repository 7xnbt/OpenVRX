// Images of programs: whole views, panels in space, and spheres around the
// viewer.  The result is always multiplied by its alpha already.

Texture2DArray<float4> picture : register(t0);
// How far beside a place of a view the image has what belongs there now.
Texture2D<float2> shift : register(t1);
SamplerState smooth_sampler : register(s0);
SamplerState mip_sampler : register(s1);

cbuffer Layer : register(b1) {
    // Panels: from their space to the tracking space.  Views: the turn from
    // this eye's directions to those of the image's view.  Spheres: from the
    // eye's space to the sphere's.
    float4x4 placement;
    // Part of the image: u0, v0, u1, v1.  v0 is the upper edge as seen.
    float4 bounds;
    // Views: edges of the image's view.  Spheres: horizontal angle, upper
    // and lower vertical angle, radius (0: infinitely far).  Panels: sine
    // and cosine of the tilt before they are bent.
    float4 angles;
    // Panels: width along the surface, height, 1 / radius of the curve (0:
    // flat), number of strips.
    float4 shape;
    // Multiplied with and added to the image's values.
    float4 scale;
    float4 bias;
    // Size of the image in texels, opacity, number of mip levels.
    float4 texels;
    // HOW_* flags.
    uint4 how;
};

static const uint HOW_OPAQUE = 1;        // ignore alpha
static const uint HOW_STRAIGHT = 2;      // not yet multiplied by alpha
static const uint HOW_ENCODED = 4;       // gamma-encoded, and the view doesn't know
static const uint HOW_HARD = 8;          // edges meet those of other images
static const uint HOW_MOVED = 16;        // `shift` counts
static const float PI = 3.14159265;

float4 decoded(float4 c) {
    if (how.x & HOW_ENCODED) {
        c.rgb = to_linear(c.rgb);
    }
    return c;
}

float4 texel(float2 uv) {
    return decoded(picture.SampleLevel(smooth_sampler, float3(uv, 0.0), 0.0));
}

// The average of the part of the image a pixel covers: one sample unless
// the image is shown smaller than it is.
float4 covered(float2 uv, float2 dx, float2 dy) {
    float2 inset = 0.5 / texels.xy;
    float2 low = min(bounds.xy, bounds.zw) + inset;
    float2 high = max(max(bounds.xy, bounds.zw) - inset, low);
    float2 footprint = float2(length(dx * texels.xy), length(dy * texels.xy));
    float4 sum = 0.0;
    if (texels.w > 1.5 && max(footprint.x, footprint.y) > 1.5) {
        // The program made smaller versions of it.
        sum = decoded(picture.SampleGrad(mip_sampler, float3(clamp(uv, low, high), 0.0), dx, dy));
    } else {
        float2 steps = clamp(ceil(footprint * 0.75), 1.0, 4.0);
        [loop] for (float y = 0.5; y < steps.y; y += 1.0) {
            [loop] for (float x = 0.5; x < steps.x; x += 1.0) {
                sum += texel(clamp(uv + dx * (x / steps.x - 0.5) + dy * (y / steps.y - 0.5), low, high));
            }
        }
        sum /= steps.x * steps.y;
    }
    return sum;
}

// Apply the layer's rules to a colour of the image.  `cover` is the part of
// the pixel that the layer covers.
float4 finished(float4 c, float cover) {
    c = max(c * scale + bias, 0.0);
    c.a = (how.x & HOW_OPAQUE) ? 1.0 : min(c.a, 1.0);
    if (how.x & HOW_STRAIGHT) {
        c.rgb *= c.a;
    }
    return c * (cover * texels.z);
}

// How much of a pixel is inside 0..1, given how far one pixel goes.
float inside(float2 at, float2 pixel) {
    float2 edge = saturate(min(at, 1.0 - at) / max(pixel, 1e-7) + 0.5);
    return edge.x * edge.y;
}

// How far one pixel goes, along each of two coordinates.
float2 reach(float2 dx, float2 dy) {
    return float2(length(float2(dx.x, dy.x)), length(float2(dx.y, dy.y)));
}

// --- The world as a program drew it, for where the eye looks now.

float4 view_ps(Full input) : SV_Target {
    float3 d = mul((float3x3)placement, view_ray(input.position.xy));
    // How far inside of each of the view's edges the direction is.  That
    // changes evenly from pixel to pixel, also far outside, and no direction
    // behind the viewer is inside of all four.
    float4 within = float4(d.x + angles.x * d.z, -d.x - angles.y * d.z, -d.y - angles.z * d.z, d.y + angles.w * d.z);
    float4 across = ddx(within), down = ddy(within);
    // Images that meet may overlap by a hair, but never leave a gap.
    float4 sides = (how.x & HOW_HARD) ? step(-2e-4, within) : saturate(within / max(sqrt(across * across + down * down), 1e-7) + 0.5);
    float cover = sides.x * sides.y * sides.z * sides.w;
    // Keeps the division sane where there is nothing to see anyway.
    float depth = max(-d.z, 1e-4);
    float2 at = float2(d.x / depth - angles.x, angles.z - d.y / depth) / float2(angles.y - angles.x, angles.z - angles.w);
    float2 dx = ddx(at), dy = ddy(at);
    if (cover <= 0.0) {
        discard;
    }
    if (how.x & HOW_MOVED) {
        at += shift.SampleLevel(smooth_sampler, saturate(at), 0.0);
    }
    float2 span = bounds.zw - bounds.xy;
    return finished(covered(bounds.xy + at * span, dx * span, dy * span), cover);
}

// --- Panels: flat, or bent around a vertical axis in front of them.

struct Panel {
    float4 position : SV_Position;
    // Place on the panel, 0..1 from its upper left.
    float2 at : TEXCOORD0;
};

// A closed cylinder has no left and right edge.
bool closed() {
    return shape.x * shape.z > 2.0 * PI - 1e-3;
}

Panel panel_vs(uint id : SV_VertexID) {
    float2 at = float2((id >> 1) / shape.w, 1.0 - (id & 1));
    float4 middle = mul(clip_from_room, mul(placement, float4(0.0, 0.0, 0.0, 1.0)));
    // A little larger than the panel, so that its edges can be smoothed.
    float margin = 3.0 * max(middle.w, 0.05) * (fov.y - fov.x) * extent.z;
    float2 more = min(margin / shape.xy, 0.25);
    at += (at * 2.0 - 1.0) * float2(closed() ? 0.0 : more.x, more.y);
    float along = (at.x - 0.5) * shape.x;
    float up = (0.5 - at.y) * shape.y;
    // Tilted around its horizontal middle first, then bent.
    float3 p = float3(along, up * angles.y, up * angles.x);
    if (shape.z > 0.0) {
        float angle = along * shape.z;
        float radius = 1.0 / shape.z;
        float away = radius - p.z;
        p.xz = float2(away * sin(angle), radius - away * cos(angle));
    }
    Panel output;
    output.position = mul(clip_from_room, mul(placement, float4(p, 1.0)));
    output.at = at;
    return output;
}

float4 panel_ps(Panel input) : SV_Target {
    float2 dx = ddx(input.at), dy = ddy(input.at);
    float cover = inside(float2(closed() ? 0.5 : input.at.x, input.at.y), reach(dx, dy));
    float2 span = bounds.zw - bounds.xy;
    float4 c = finished(covered(bounds.xy + input.at * span, dx * span, dy * span), cover);
    // What can't be seen must not hide the controllers behind it.
    if (max(max(c.r, c.g), max(c.b, c.a)) < 0.002) {
        discard;
    }
    return c;
}

// --- Part of a sphere, seen from inside.

float4 globe_ps(Full input) : SV_Target {
    float3 d = normalize(mul((float3x3)placement, view_ray(input.position.xy)));
    float3 p = d;
    float hit = 1.0;
    if (angles.w > 0.0) {
        float3 origin = float3(placement._m03, placement._m13, placement._m23);
        float b = dot(origin, d);
        float square = b * b - dot(origin, origin) + angles.w * angles.w;
        float t = sqrt(max(square, 0.0)) - b;
        hit = square > 0.0 && t > 0.0 ? 1.0 : 0.0;
        p = normalize(origin + d * t);
    }
    float2 at = float2(atan2(p.x, -p.z) / angles.x + 0.5, (angles.y - asin(clamp(p.y, -1.0, 1.0))) / (angles.y - angles.z));
    float turn = 2.0 * PI / angles.x;
    float2 dx = ddx(at), dy = ddy(at);
    // The angle jumps by a whole turn behind the viewer.
    dx.x -= round(dx.x / turn) * turn;
    dy.x -= round(dy.x / turn) * turn;
    // A sphere that closes has no edge there, nor at the poles.
    float2 edge_at = float2(turn < 1.0001 ? 0.5 : at.x, abs(angles.y - angles.z) > PI - 1e-3 ? 0.5 : at.y);
    float cover = hit * inside(edge_at, reach(dx, dy));
    if (cover <= 0.0) {
        discard;
    }
    float2 span = bounds.zw - bounds.xy;
    return finished(covered(bounds.xy + at * span, dx * span, dy * span), cover);
}
