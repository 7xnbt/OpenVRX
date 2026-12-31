// What somebody sees while no application draws a world.  Its space is the
// room's standing space: y = 0 is the floor.

Texture2DArray<float4> panorama : register(t0);
SamplerState panorama_sampler : register(s0);

cbuffer Place : register(b1) {
    // From the eye's space to the place's.
    float4x4 place_from_eye;
    float4 horizon;          // w: brightness of everything
    float4 ground;           // w: how fast it turns into the horizon's colour
    float4 grid;             // w: 1 with lines on the ground
    float4 dome;             // x: its radius, y: height of its middle
};

float3 direction(float2 pixel) {
    return normalize(mul((float3x3)place_from_eye, view_ray(pixel)));
}

// How much of a line of the given width a pixel sees, at distance `from` of
// its middle.  Thin lines get fainter instead of flickering.
float2 seen_line(float2 from, float width, float2 pixel) {
    float2 sharp = saturate((width * 0.5 - from) / pixel + 0.5);
    return sharp * min(width / pixel, 1.0);
}

// A plain ground, with lines a metre apart, below a plain colour.
float4 ground_ps(Full input) : SV_Target {
    float3 d = direction(input.position.xy);
    // Never below the floor, also when the tracking is confused.
    float height = max(place_from_eye._m13, 0.05);
    float far = height / max(-d.y, 1e-4);
    float2 p = float2(place_from_eye._m03, place_from_eye._m23) + d.xz * far;
    float2 pixel = max(float2(length(float2(ddx(p.x), ddy(p.x))), length(float2(ddx(p.y), ddy(p.y)))), 1e-5);
    float2 lines = seen_line(abs(frac(p - 0.5) - 0.5), 0.012, pixel);
    float3 c = lerp(ground.rgb, grid.rgb, max(lines.x, lines.y) * exp(-far * 0.11) * 0.6 * grid.w);
    c = lerp(horizon.rgb, c, d.y < -1e-4 ? exp(-far * ground.w) : 0.0);
    return float4(dithered(c * horizon.w, input.position.xy), 1.0);
}

// Nothing but the colour of the horizon.
float4 empty_ps(Full input) : SV_Target {
    return float4(horizon.rgb * horizon.w, 1.0);
}

float4 panorama_ps(Full input) : SV_Target {
    float3 d = direction(input.position.xy);
    float2 at = float2(atan2(d.x, -d.z) / (2.0 * 3.14159265) + 0.5, acos(clamp(d.y, -1.0, 1.0)) / 3.14159265);
    float2 dx = ddx(at), dy = ddy(at);
    // The picture's edges meet behind the viewer.
    dx.x -= round(dx.x);
    dy.x -= round(dy.x);
    return float4(dithered(panorama.SampleGrad(panorama_sampler, float3(at, 0.0), dx, dy).rgb * horizon.w, input.position.xy), 1.0);
}

// Where in a picture that has a size the eye sees what lies in direction `d`:
// on the floor, as far as the dome around the middle of the room reaches, and
// everywhere else on the dome's far side.  `direction` in `openvrx_config::dome`
// is the same for the processor.
float3 seen_in_dome(float3 eye, float3 d) {
    // Never below the floor, as with the plain ground.
    float height = max(eye.y, 0.05);
    float3 from = float3(eye.x, height - dome.y, eye.z);
    float along = dot(from, d);
    float inside = along * along - dot(from, from) + dome.x * dome.x;
    float to_middle = sqrt(max(inside, 0.0));
    float near = -along - to_middle, far = -along + to_middle;
    float ground_at = height / max(-d.y, 1e-6);
    bool on_floor = d.y < 0.0 && ground_at >= near && ground_at <= far;
    float3 seen = normalize(from + d * (on_floor ? ground_at : far));
    // Past the dome, for who is outside, the picture is endlessly far away.
    return inside < 0.0 || far < 0.0 ? d : seen;
}

// How far a place in the picture moves along with its direction.  The place
// itself would jump where the picture's edges meet.
float2 shift(float3 d, float3 by) {
    float beside = length(d.xz);
    float2 ahead = d.xz / max(beside, 1e-4);
    // At the feet a pixel sees much of a row, but all of that is nearly the
    // same direction.  With more than the filter can stretch, it would blur.
    float across = (by.z * ahead.x - by.x * ahead.y) / (2.0 * 3.14159265 * max(beside, 0.125));
    float down = (d.y * dot(by.xz, ahead) - by.y * beside) / 3.14159265;
    return float2(across, down);
}

// The same picture with a size.
float4 dome_ps(Full input) : SV_Target {
    float3 eye = float3(place_from_eye._m03, place_from_eye._m13, place_from_eye._m23);
    float3 d = seen_in_dome(eye, direction(input.position.xy));
    float2 at = float2(atan2(d.x, -d.z) / (2.0 * 3.14159265) + 0.5, acos(clamp(d.y, -1.0, 1.0)) / 3.14159265);
    float2 dx = shift(d, ddx(d)), dy = shift(d, ddy(d));
    return float4(dithered(panorama.SampleGrad(panorama_sampler, float3(at, 0.0), dx, dy).rgb * horizon.w, input.position.xy), 1.0);
}
