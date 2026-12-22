// The place somebody stands in while no application draws one.  Its space is
// the room's standing space: y = 0 is the floor.

Texture2DArray<float4> panorama : register(t0);
SamplerState panorama_sampler : register(s0);

cbuffer Place : register(b1) {
    // From the eye's space to the place's.
    float4x4 place_from_eye;
    float4x4 clip_from_place;
    float4 zenith;           // w: brightness
    float4 horizon;          // w: density of the haze
    float4 haze;             // just below the horizon; w: seconds
    float4 sun_direction;
    float4 sun_color;
    float4 sky_light;        // what the sky adds to everything
    float4 ground;           // w: 1 with a grid
    float4 ground_dark;
    float4 grid;
};

float3 direction(float2 pixel) {
    return normalize(mul((float3x3)place_from_eye, view_ray(pixel)));
}

float3 sky(float3 d) {
    float3 c = lerp(horizon.rgb, zenith.rgb, sqrt(saturate(d.y)));
    c = lerp(c, haze.rgb, smoothstep(0.0, -0.18, d.y));
    float towards = saturate(dot(d, sun_direction.xyz));
    // No disc: a bright spot in front of the eyes isn't calm.
    c += sun_color.rgb * (pow(towards, 600.0) * 1.2 + pow(towards, 40.0) * 0.22 + pow(towards, 6.0) * 0.10);
    if (d.y > 0.02) {
        // Thin high clouds that drift slowly.
        float2 p = d.xz / (d.y + 0.08) * 1.6 + float2(haze.w * 0.004, haze.w * 0.0015);
        float n = noise(p) * 0.55 + noise(p * 2.3) * 0.3 + noise(p * 5.1) * 0.15;
        float cloud = smoothstep(0.58, 0.85, n) * smoothstep(0.02, 0.25, d.y);
        c = lerp(c, lerp(horizon.rgb, 1.0, 0.6) + sun_color.rgb * 0.08, cloud * 0.45);
    }
    return c;
}

// The part of `c` that is left after `far` metres of air.
float3 through_air(float3 c, float3 d, float far) {
    float3 air = sky(normalize(float3(d.x, max(d.y, 0.0), d.z)));
    return lerp(air, c, exp(-far * horizon.w));
}

// How much of a line of the given width a pixel sees, at distance `from` of
// its middle.  Thin lines get fainter instead of flickering.
float2 seen_line(float2 from, float width, float2 pixel) {
    float2 sharp = saturate((width * 0.5 - from) / pixel + 0.5);
    return sharp * min(width / pixel, 1.0);
}

float3 floor_color(float2 p, float far) {
    float2 pixel = max(float2(length(float2(ddx(p.x), ddy(p.x))), length(float2(ddx(p.y), ddy(p.y)))), 1e-5);
    float size = max(pixel.x, pixel.y);
    // Ripples the wind left, and larger patches.  Detail that a pixel can't
    // hold fades to its average.
    float ripples = noise(float2(p.x * 1.7 + p.y * 0.4, p.y * 6.0));
    float patches = noise(p * 0.35 + 7.0);
    float fine = noise(p * 38.0);
    float n = lerp(0.5, ripples, saturate(1.5 - size * 6.0)) * 0.55 + lerp(0.5, patches, saturate(1.5 - size * 0.4)) * 0.35
        + lerp(0.5, fine, saturate(1.5 - size * 38.0)) * 0.10;
    float3 c = lerp(ground_dark.rgb, ground.rgb, 0.45 + 0.6 * n);
    c *= sky_light.rgb * 0.5 + sun_color.rgb * saturate(sun_direction.y) * 0.6;
    if (ground.w > 0.5) {
        float2 from = abs(frac(p - 0.5) - 0.5);
        float2 lines = seen_line(from, 0.012, pixel);
        float l = max(lines.x, lines.y) * exp(-far * 0.11);
        c = lerp(c, grid.rgb, l * 0.6);
    }
    return c;
}

float4 drawn_ps(Full input) : SV_Target {
    float3 d = direction(input.position.xy);
    // Never below the floor, also when the tracking is confused.
    float height = max(place_from_eye._m13, 0.05);
    float down = max(-d.y, 1e-4);
    float far = height / down;
    float2 p = float2(place_from_eye._m03, place_from_eye._m23) + d.xz * far;
    float3 c = floor_color(p, far);
    c = d.y < -1e-4 ? through_air(c, d, far) : sky(d);
    return float4(dithered(toned(c) * zenith.w, input.position.xy), 1.0);
}

// Nothing but the colour of the horizon.
float4 empty_ps(Full input) : SV_Target {
    return float4(horizon.rgb * zenith.w, 1.0);
}

float4 panorama_ps(Full input) : SV_Target {
    float3 d = direction(input.position.xy);
    float2 at = float2(atan2(d.x, -d.z) / (2.0 * 3.14159265) + 0.5, acos(clamp(d.y, -1.0, 1.0)) / 3.14159265);
    float2 dx = ddx(at), dy = ddy(at);
    // The picture's edges meet behind the viewer.
    dx.x -= round(dx.x);
    dy.x -= round(dy.x);
    return float4(dithered(panorama.SampleGrad(panorama_sampler, float3(at, 0.0), dx, dy).rgb * zenith.w, input.position.xy), 1.0);
}

struct Dune {
    float4 position : SV_Position;
    float3 at : TEXCOORD0;
    float3 normal : TEXCOORD1;
};

Dune dunes_vs(float3 at : POSITION, float3 normal : NORMAL) {
    Dune output;
    output.position = mul(clip_from_place, float4(at, 1.0));
    output.at = at;
    output.normal = normal;
    return output;
}

float4 dunes_ps(Dune input) : SV_Target {
    float3 n = normalize(input.normal);
    float3 eye = float3(place_from_eye._m03, place_from_eye._m13, place_from_eye._m23);
    float3 away = input.at - eye;
    float far = length(away);
    float3 c = lerp(ground_dark.rgb, ground.rgb * 1.08, saturate(input.at.y / 5.0) * 0.6 + 0.4);
    c *= sky_light.rgb * (0.35 + 0.2 * n.y) + sun_color.rgb * saturate(dot(n, sun_direction.xyz)) * 0.62;
    c = through_air(c, away / far, far);
    // They rise out of the ground without a seam.
    return float4(dithered(toned(c) * zenith.w, input.position.xy), 1.0) * smoothstep(0.0, 0.35, input.at.y);
}
