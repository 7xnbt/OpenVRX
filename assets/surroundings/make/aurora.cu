// Broad curtains of an aurora over dark mountains, and a still, dark lake that
// mirrors them softly.

// The air near the horizon: lighter where the aurora stands.
FN float3 haze(float3 d) {
    float side = sat(0.5f + 0.5f * dot(d, normalize(V(0.10f, 0.0f, -1.0f))));
    return mix(srgb(0x1C2E39), srgb(0x2E6067), side * side);
}

FN float3 night(float3 d) { return mix(srgb(0x0C1426), haze(d), 0.75f * expf(-fabsf(d.y) * 3.2f) + 0.25f * expf(-fabsf(d.y) * 11.0f)); }

// A curtain hangs 100 kilometres up from a line that passes the user `away`, at
// an angle, and swings to and fro.  Lengths are kilometres.
struct Curtain { float away, angle, swing, bends, start, thick, tall, bright; };

FN float3 aurora(float3 d, float soft) {
    const Curtain all[3] = {{190.0f, 0.60f, 45.0f, 0.0070f, 4.2f, 15.0f, 75.0f, 1.0f}, {400.0f, -0.10f, 70.0f, 0.0070f, 0.2f, 20.0f, 95.0f, 1.2f}, {-40.0f, 0.80f, 60.0f, 0.0070f, 4.6f, 40.0f, 60.0f, 0.10f}};
    float3 sum = V(0.0f);
    if (d.y < 0.01f) return sum;
    const int N = 72;
    for (int i = 0; i < N; i++) {
        float k = (i + 0.5f) / N, high = 92.0f + 260.0f * k * k, step = 520.0f * k / N;
        // The earth is round: far away the same height is lower in the sky.
        float b = 6371.0f * d.y, root = sqrtf(b * b + 2.0f * 6371.0f * high + high * high), t = root - b;
        float path = step * (6371.0f + high) / root * gauss(t, 460.0f), over = high - 98.0f;
        float3 color = mix(srgb(0x55DDB0), srgb(0x6A66CC), smooth(6.0f, 85.0f, over));
        for (int c = 0; c < 3; c++) {
            Curtain s = all[c];
            float2 q = turn(W(d.x * t, -d.z * t), s.angle);
            float off = q.y - s.away - s.swing * (sinf(q.x * s.bends + s.start) + 0.30f * sinf(q.x * s.bends * 2.3f + s.start * 2.0f));
            float here = gauss(off, s.thick * soft) / soft * smooth(-5.0f, 11.0f, over) * expf(-fmaxf(over, 0.0f) / s.tall) * s.bright;
            sum = sum + color * (here * path * (0.40f + 0.60f * smooth(-0.9f, 0.9f, sinf(q.x * s.bends * 0.7f + s.start * 3.0f))));
        }
    }
    return sum * 0.0064f;
}

// Both shores, as they are or in the lake.
FN float3 land(float3 behind, float3 d, float a, float rise, float soft) {
    const Corner far[] = {
        {-176, 6.4f}, {-164, 9.4f}, {-156, 7.2f}, {-148, 7.8f}, {-132, 4.6f}, {-116, 8.4f}, {-108, 6.8f}, {-98, 9.0f}, {-84, 5.4f},
        {-70, 7.4f}, {-58, 5.0f}, {-43, 8.4f}, {-36, 6.0f}, {-28, 6.2f}, {-13, 3.0f}, {-3, 5.2f}, {4, 3.8f}, {15, 7.4f}, {21, 5.2f}, {32, 3.4f},
        {44, 7.0f}, {60, 4.6f}, {76, 8.6f}, {84, 7.0f}, {92, 7.6f}, {108, 4.4f}, {124, 8.2f}, {132, 6.6f}, {142, 9.2f}, {154, 5.8f}, {168, 7.4f}};
    const Corner near[] = {
        {-172, 4.0f}, {-150, 1.2f}, {-128, 5.6f}, {-120, 5.4f}, {-106, 11.8f}, {-98, 9.2f}, {-90, 9.8f}, {-74, 14.6f}, {-66, 10.2f}, {-60, 10.0f}, {-44, 3.6f}, {-34, 2.8f}, {-16, 0.4f}, {14, 0.2f},
        {28, 1.6f}, {39, 5.4f}, {45, 5.4f}, {60, 13.4f}, {68, 9.8f}, {76, 10.4f}, {92, 4.2f}, {110, 1.6f}, {130, 5.0f}, {146, 9.6f}, {154, 7.4f}, {162, 7.8f}, {176, 5.4f}};
    Slopes s = {srgb(0x192B35), srgb(0x0F1923), haze(d), -70.0f};
    behind = mountains(behind, LINE(far), s, a, rise, 0.36f, 3.0f, soft);
    return mountains(behind, LINE(near), s, a, rise, 0.0f, 2.4f, soft);
}

FN float3 see(float3 d) {
    float a = atan2f(d.x, -d.z) * 180.0f / PI, rise = atan2f(d.y, length(W(d.x, d.z))) * 180.0f / PI;
    if (d.y >= 0.0f) return land(night(d) + aurora(d, 1.0f) + stars(d, 160, 11), d, a, rise, 0.03f);
    // The lake mirrors less the steeper one looks into it.
    float3 m = V(d.x, -d.y, d.z), shown = land(night(m) + aurora(m, 2.0f), m, a, -rise, 0.1f - 0.12f * rise);
    float3 c = mix(srgb(0x12212B), shown, 0.05f + 0.75f * powf(1.0f + d.y, 4.0f));
    return mix(c, haze(d), 0.70f * expf(rise / 2.2f));
}
