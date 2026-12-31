// A coast at the blue hour: a smooth sea, one headland, and a plain beach.

FN float3 sky(float3 d) {
    float up = fabsf(d.y), side = sat(0.5f + 0.5f * dot(d, normalize(V(0.34f, 0.0f, -0.94f))));
    float3 c = mix(srgb(0x14243A), mix(srgb(0x2C4760), srgb(0x7298B4), side * side), expf(-up * 3.2f));
    return mix(c, srgb(0xE8D0A9), 0.60f * expf(-up * 13.0f) * powf(side, 7.0f));
}

// The headland on the left, and low land behind the beach.
FN float3 land(float3 behind, float3 d, float a, float rise, float soft) {
    const Corner line[] = {
        {-172, 3.0f}, {-150, 3.8f}, {-128, 3.4f}, {-108, 5.6f}, {-96, 6.2f}, {-80, 11.0f}, {-72, 9.6f}, {-62, 6.2f}, {-50, 4.4f}, {-41, 2.6f}, {-35, 2.6f}, {-28, 1.5f}, {-23, 0.9f}, {-20, 0.0f}, {-18, -2.0f},
        {78, -2.0f}, {92, 0.6f}, {112, 2.2f}, {132, 2.0f}, {156, 3.4f}};
    Slopes s = {srgb(0x2A4056), srgb(0x182838), sky(V(d.x, 0.0f, d.z)), 20.0f};
    return mountains(behind, LINE(line), s, a, rise, 0.08f, 1.3f, soft);
}

FN float3 see(float3 d) {
    float a = atan2f(d.x, -d.z) * 180.0f / PI, rise = atan2f(d.y, length(W(d.x, d.z))) * 180.0f / PI;
    if (d.y >= 0.0f) return land(sky(d) + stars(d, 50, 31), d, a, rise, 0.03f);
    // The sea: a soft mirror of the sky.
    float3 shown = land(sky(normalize(V(d.x, 0.02f - 1.5f * d.y, d.z))), d, a, -rise, 0.1f - 0.15f * rise);
    float3 sea = mix(srgb(0x1A2F42), shown, 0.05f + 0.80f * powf(1.0f + d.y, 4.0f));
    // The beach is a wide bow; `dry` is how far a point is from the water's edge.
    float2 p = W(d.x, -d.z) * (EYE / -d.y), q = turn(p, -0.20f);
    float dry = 5.6f - q.y + 0.34f * (sqrtf(q.x * q.x + 180.0f) - 13.4f);
    float3 sand = mix(srgb(0x454245), sky(V(d.x, 0.12f, d.z)), 0.75f * (1.0f - expf(EYE / d.y / 42.0f)));
    // Where it is wet it is darker and mirrors a little.
    sand = mix(mix(srgb(0x2B323C), shown, 0.65f * powf(1.0f + d.y, 1.6f)), sand, smooth(0.0f, 3.6f, dry));
    return mix(sea, sand, smooth(-0.25f, 0.25f, dry));
}
