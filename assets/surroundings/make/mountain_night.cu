// A clear mountain night: wide dark mountains one behind the other, haze in the
// valley between them, and a plain meadow.

// The last light of the day is ahead, the moon stands high on the left.
FN float3 haze(float3 d) {
    float side = sat(0.5f + 0.5f * dot(d, normalize(V(0.45f, 0.0f, -0.89f))));
    return mix(srgb(0x1C2836), srgb(0x4C6880), side * side);
}

FN float3 sky(float3 d) {
    float up = fmaxf(d.y, 0.0f);
    float3 c = mix(srgb(0x0F1528), haze(d), 0.7f * expf(-up * 2.6f) + 0.3f * expf(-up * 9.0f));
    // The Milky Way, as a faint band.
    return c + srgb(0x8DB2DC) * (0.013f * gauss(dot(d, normalize(V(0.90f, 0.38f, 0.34f))), 0.16f) * smooth(0.05f, 0.6f, up));
}

FN float3 see(float3 d) {
    float a = atan2f(d.x, -d.z) * 180.0f / PI, rise = atan2f(d.y, length(W(d.x, d.z))) * 180.0f / PI;
    const Corner far[] = {
        {-178, 6.2f}, {-168, 9.0f}, {-161, 6.8f}, {-152, 7.8f}, {-138, 4.6f}, {-126, 8.4f}, {-119, 6.4f}, {-110, 7.4f}, {-94, 4.4f},
        {-80, 6.4f}, {-66, 4.4f}, {-54, 6.8f}, {-44, 5.0f}, {-32, 8.6f}, {-27, 8.4f}, {-18, 13.4f}, {-12, 9.4f}, {-8, 9.4f}, {2, 5.6f}, {9, 7.8f}, {13, 7.0f}, {26, 3.8f},
        {40, 5.0f}, {58, 3.6f}, {74, 6.6f}, {82, 5.4f}, {92, 8.4f}, {104, 5.4f}, {116, 7.4f}, {130, 4.6f}, {146, 8.2f}, {153, 6.4f}, {162, 7.2f}, {172, 4.8f}};
    const Corner mid[] = {
        {-174, 6.0f}, {-158, 2.6f}, {-142, 6.8f}, {-134, 5.6f}, {-120, 10.2f}, {-112, 7.6f}, {-104, 8.4f}, {-86, 3.4f}, {-72, 8.6f}, {-66, 7.6f}, {-55, 12.6f}, {-48, 9.0f}, {-43, 9.2f}, {-30, 4.0f}, {-14, 1.2f}, {0, 0.6f},
        {10, 1.8f}, {20, 5.8f}, {25, 5.6f}, {35, 13.6f}, {41, 10.0f}, {46, 10.0f}, {62, 4.4f}, {74, 6.4f}, {90, 3.0f}, {108, 8.6f}, {115, 7.4f}, {126, 11.2f}, {136, 7.4f}, {143, 7.8f}, {164, 3.2f}};
    const Corner near[] = {
        {-170, 11.5f}, {-160, 8.6f}, {-152, 8.8f}, {-128, 2.0f}, {-108, 1.0f}, {-92, 5.6f}, {-86, 5.4f}, {-74, 14.0f}, {-67, 10.0f}, {-62, 10.0f}, {-44, 1.8f}, {-24, 0.0f}, {14, 0.0f},
        {36, 1.4f}, {52, 7.0f}, {58, 7.0f}, {70, 16.4f}, {78, 11.8f}, {85, 12.0f}, {108, 3.6f}, {130, 1.0f}, {150, 4.0f}, {158, 7.6f}, {164, 7.6f}, {176, 11.0f}};
    float3 air = haze(d), c = sky(d) + stars(d, 260, 23);
    Slopes s = {srgb(0x1A2734), srgb(0x111A25), air, -62.0f};
    c = mountains(c, LINE(far), s, a, rise, 0.22f, 3.2f, 0.03f);
    c = mountains(c, LINE(mid), s, a, rise, 0.14f, 2.8f, 0.03f);
    c = mountains(c, LINE(near), s, a, rise, 0.0f, 2.2f, 0.03f);
    // The meadow ends in a low, wide rim; the valley is behind it.
    float round = a * PI / 180.0f, rim = 0.2f + 1.7f * around(round, 1.3f, 71) + 0.5f * around(round, 3.0f, 72);
    float3 meadow = mix(srgb(0x1F292A), mix(srgb(0x26343A), air, 0.20f), expf(fminf(rise - rim, 0.0f) / 9.0f));
    return mix(c, meadow, smooth(0.05f, -0.05f, rise - rim));
}
