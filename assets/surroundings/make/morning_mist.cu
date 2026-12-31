// A lake in early light: hills behind bands of mist, a group of firs on a
// tongue of land and their reflection, and a plain bank.

FN float3 mist(float3 d) {
    float side = sat(0.5f + 0.5f * dot(d, normalize(V(-0.30f, 0.0f, -0.95f))));
    return mix(srgb(0x60777D), srgb(0xB1AB99), powf(side, 3.0f));
}

FN float3 sky(float3 d) { return mix(srgb(0x405664), mist(d), expf(-fabsf(d.y) * 1.9f)); }

// How far a point `x` beside the trunk of a fir and at `rise` is from it: a slim
// cone, `high` degrees high, with a few broad rows of branches.
FN float fir(float x, float rise, float high, float number) {
    if (rise > high) return length(W(x, rise - high));
    float rows = 6.0f * (1.0f - rise / high) + number + (x < 0.0f ? 0.45f : 0.0f), f = rows - floorf(rows);
    return fabsf(x) - (high - rise) * (0.125f + 0.045f * f * smooth(1.0f, 0.8f, f));
}

FN float3 land(float3 behind, float3 d, float a, float rise, float soft) {
    const Corner far[] = {{-170, 7.0f}, {-140, 11.0f}, {-112, 7.6f}, {-80, 13.0f}, {-60, 9.0f}, {-44, 11.6f}, {-18, 5.4f}, {2, 6.8f}, {14, 6.0f}, {34, 13.0f}, {44, 11.0f}, {58, 12.0f}, {84, 6.0f}, {110, 10.4f}, {146, 7.2f}};
    const Corner near[] = {{-176, 5.4f}, {-150, 3.0f}, {-124, 6.4f}, {-96, 4.4f}, {-68, 7.4f}, {-42, 3.8f}, {-20, 1.6f}, {4, 1.0f}, {26, 2.4f}, {62, 7.0f}, {92, 3.6f}, {120, 3.0f}, {150, 5.6f}};
    float3 air = mist(d);
    Slopes s = {srgb(0x3E535B), srgb(0x364A52), air, -18.0f};
    float3 c = mountains(behind, LINE(far), s, a, rise, 0.50f, 6.0f, soft);
    c = mountains(c, LINE(near), s, a, rise, 0.36f, 3.0f, soft);
    // The tongue of land, and the firs on it: where they stand and how high they are.
    const float2 firs[] = {{-45.0f, 3.2f}, {-41.6f, 5.0f}, {-40.0f, 3.8f}, {-36.8f, 7.2f}, {-34.9f, 5.4f}, {-31.6f, 9.0f}, {-29.4f, 6.6f}, {-28.0f, 7.6f}, {-24.2f, 4.2f}, {-20.6f, 5.6f}, {-19.2f, 3.6f}, {-13.4f, 3.2f}};
    float off = rise - 0.5f * smooth(-7.0f, -22.0f, a) * smooth(-80.0f, -45.0f, a);
    for (int i = 0; i < 12; i++) off = fminf(off, fir(a - firs[i].x, rise, firs[i].y, 0.37f * i));
    return mix(c, mix(srgb(0x24363B), air, 0.12f + 0.80f * expf(-fmaxf(rise, 0.0f) / 1.3f)), smooth(soft, -soft, off));
}

FN float3 see(float3 d) {
    float a = atan2f(d.x, -d.z) * 180.0f / PI, rise = atan2f(d.y, length(W(d.x, d.z))) * 180.0f / PI;
    if (d.y >= 0.0f) return land(sky(d), d, a, rise, 0.03f);
    float3 shown = land(sky(d), d, a, -rise, 0.1f - 0.1f * rise);
    float3 lake = mix(srgb(0x3B4F54), shown, 0.10f + 0.78f * powf(1.0f + d.y, 3.0f));
    float2 p = W(d.x, -d.z) * (EYE / -d.y), q = turn(p, 0.16f);
    float dry = 4.8f - q.y + 0.30f * (sqrtf(q.x * q.x + 120.0f) - 10.95f);
    float3 bank = mix(srgb(0x36423F), mist(d), 0.60f * (1.0f - expf(EYE / d.y / 24.0f)));
    return mix(lake, bank, smooth(-0.25f, 0.25f, dry));
}
