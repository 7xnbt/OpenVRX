// Put in front of every other shader file.
//
// All colours are linear light; the render targets encode them.  Matrices
// are applied as mul(matrix, column).

cbuffer Eye : register(b0) {
    // From the tracking space to the eye's clip space.
    float4x4 clip_from_room;
    // The eye's pose in the tracking space.
    float4x4 room_from_eye;
    // Edges of the view as tangents: left, right, up, down.
    float4 fov;
    // Size of the render target, and one divided by it.
    float4 extent;
};

struct Full {
    float4 position : SV_Position;
};

// One triangle that covers the whole target.
Full full_vs(uint id : SV_VertexID) {
    Full output;
    output.position = float4(id == 1 ? 3.0 : -1.0, id == 2 ? -3.0 : 1.0, 0.0, 1.0);
    return output;
}

// Direction in which the eye sees a pixel, in the eye's space.  The z is -1.
// Taken from the pixel's own coordinates, because interpolated ones are not
// exact enough to hit the middle of a texel.
float3 view_ray(float2 pixel) {
    float2 uv = pixel * extent.zw;
    return float3(lerp(fov.x, fov.y, uv.x), lerp(fov.z, fov.w, uv.y), -1.0);
}

float3 to_linear(float3 c) {
    c = max(c, 0.0);
    return lerp(pow((c + 0.055) / 1.055, 2.4), c / 12.92, step(c, 0.04045));
}

float hash(float2 p) {
    float3 q = frac(float3(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return frac((q.x + q.y) * q.z);
}

// Smooth noise, 0 to 1, with one bump per unit.
float noise(float2 p) {
    float2 cell = floor(p);
    float2 f = frac(p);
    float2 u = f * f * (3.0 - 2.0 * f);
    float2 low = float2(hash(cell), hash(cell + float2(1.0, 0.0)));
    float2 high = float2(hash(cell + float2(0.0, 1.0)), hash(cell + float2(1.0, 1.0)));
    return lerp(lerp(low.x, low.y, u.x), lerp(high.x, high.y, u.x), u.y);
}

// Eight bits are too few for a calm sky; a little noise hides the steps.
// Its size follows the steps of the gamma encoding at that brightness.
float3 dithered(float3 c, float2 pixel) {
    float grain = hash(pixel + 0.5) + hash(pixel * 1.7 + 17.3) - 1.0;
    return max(c + grain / 255.0 * 2.2 * pow(max(c, 1e-4), 1.2 / 2.2), 0.0);
}

// A soft shoulder, so that the sun doesn't clip to a hard spot.
float3 toned(float3 c) {
    return c / (1.0 + 0.18 * max(max(c.r, c.g), c.b));
}
