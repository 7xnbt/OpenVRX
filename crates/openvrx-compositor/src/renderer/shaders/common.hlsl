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

// How the user wants the finished picture to look; only programs whose names end
// with `_graded_ps` have it.  `paint/grade.rs` fills it in.
cbuffer Grade : register(b2) {
    // What red, green and blue are multiplied with.  w: how much of that is
    // taken back where it is bright.
    float4 grade_light;
    // The gamma curve: its power, what is added before it, and what is taken
    // away and multiplied with after it.
    float4 grade_curve;
    // Contrast, the middle it turns around, and the saturation.
    float4 grade_shape;
};

float3 to_linear(float3 c) {
    c = max(c, 0.0);
    return lerp(pow((c + 0.055) / 1.055, 2.4), c / 12.92, step(c, 0.04045));
}

float hash(float2 p) {
    float3 q = frac(float3(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return frac((q.x + q.y) * q.z);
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

// The very last thing that happens to a picture: the user's colours.  In and out
// is linear light from 0 to 1; the image it comes from and the target have eight
// bits each, gamma-encoded.  Black stays black.
float3 graded(float3 c, float2 pixel) {
    c = saturate(c) * grade_light.rgb;
    c /= 1.0 + grade_light.w * max(max(c.r, c.g), c.b);
    // As the eye sees it, more or less.
    float3 seen = sqrt(c);
    // Not every card's `pow` leaves a colour as it is for a power of 1.
    if (grade_curve.x != 1.0) {
        seen = (pow(max(seen + grade_curve.y, 1e-3), grade_curve.x) - grade_curve.z) * grade_curve.w;
    }
    // Steepest in the middle, and both ends stay where they are.
    seen += grade_shape.x * seen * (1.0 - seen) * (seen - grade_shape.y);
    c = seen * seen;
    c = saturate(lerp(dot(c, float3(0.2126, 0.7152, 0.0722)), c, grade_shape.z));
    // What falls between two steps of the target becomes one or the other by
    // chance, or steep parts of the curve would show as bands.  Less than half a
    // step, unlike `dithered`, so that what is a step already stays plain, and
    // nothing at all in black.
    float3 steps = max(2.275 * pow(max(c, 1e-5), 0.5833), 1.0 / 12.92) / 255.0;
    return saturate(c + (hash(pixel + 0.5) - 0.5) * 0.9 * min(steps, 2.0 * c));
}
