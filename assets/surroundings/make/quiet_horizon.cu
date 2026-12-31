// Very little: a dark plain, and a soft glow where it ends.

FN float3 see(float3 d) {
    float ahead = 0.5f - 0.5f * d.z, up = fabsf(d.y);
    float3 glow = mix(srgb(0x1F2B33), srgb(0x5A7D88), ahead * ahead);
    if (d.y >= 0.0f) return mix(srgb(0x0D1117), glow, 0.62f * expf(-up * 5.5f) + 0.30f * expf(-up * 18.0f));
    // The plain is even, with a sheen of the glow far away.
    return mix(srgb(0x191E22), glow, 0.24f * expf(-up * 5.0f) + 0.32f * expf(-up * 20.0f));
}
