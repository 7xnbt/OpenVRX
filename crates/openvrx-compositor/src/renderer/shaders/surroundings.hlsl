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
