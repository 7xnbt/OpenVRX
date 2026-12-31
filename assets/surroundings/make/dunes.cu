// A few large dunes long after the sun has set: soft light from where it went
// down, a thin moon, and plain sand.

// Where the sun went down, to the left of ahead.
FN float3 west() { return normalize(V(-0.66f, 0.0f, -0.75f)); }

FN float3 sky(float3 d) {
    float up = fmaxf(d.y, 0.0f), side = sat(0.5f + 0.5f * dot(d, west()));
    float3 c = mix(srgb(0x1A2232), mix(srgb(0x454759), srgb(0x9A7B7C), side * side), expf(-up * 3.4f));
    c = mix(c, srgb(0xDDA27B), 0.72f * expf(-up * 9.0f) * powf(side, 4.0f));
    return mix(c, srgb(0xF0CFA0), 0.45f * expf(-up * 22.0f) * powf(side, 12.0f));
}

FN float3 cross(float3 a, float3 b) { return V(a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x); }

FN float3 moon(float3 d) {
    float3 m = normalize(V(-0.30f, 0.34f, -0.90f)), side = normalize(cross(V(0, 1, 0), m)), up = cross(m, side);
    if (dot(d, m) < 0.9f) return V(0.0f);
    float2 at = W(dot(d, side), dot(d, up)) * (1.0f / 0.0135f);
    float light = smooth(1.05f, 0.95f, length(at)) * smooth(0.92f, 1.06f, length(at - W(0.36f, 0.34f)));
    return srgb(0xFFF0D8) * (0.95f * light + 0.03f * gauss(length(at), 2.6f));
}

// A dune: the middle of its crest, which way the crest runs, how long it is to
// each side, how wide its gentle back, how high, and how far the crest swings.
struct Dune { float x, y, run, reach, back, high, swing; };

// The smaller of two, with a round edge `k` wide where they meet.
FN float soft_min(float a, float b, float k) { float h = sat(0.5f + 0.5f * (b - a) / k); return mix(b, a, h) - k * h * (1.0f - h); }

FN float ground(float2 p) {
    const Dune all[] = {
        {70.0f, 138.0f, -2.16f, 150.0f, 88.0f, 28.0f, 15.0f}, {-95.0f, 250.0f, -2.45f, 200.0f, 130.0f, 27.0f, 24.0f}, {-170.0f, 40.0f, -2.9f, 140.0f, 80.0f, 19.0f, 16.0f},
        {-70.0f, -150.0f, -1.45f, 150.0f, 95.0f, 24.0f, -16.0f}, {130.0f, -110.0f, -2.6f, 170.0f, 95.0f, 21.0f, 20.0f}, {330.0f, 270.0f, -2.0f, 320.0f, 190.0f, 50.0f, 40.0f}, {40.0f, 640.0f, -2.2f, 420.0f, 240.0f, 54.0f, 50.0f}};
    float sum = 0.0f;
    for (int i = 0; i < 7; i++) {
        Dune s = all[i];
        float2 q = turn(p - W(s.x, s.y), -s.run);
        float k = q.x / s.reach, off = q.y - s.swing * sinf(2.6f * k), end = sq(sat(1.0f - k * k));
        float up = off < 0.0f ? powf(fmaxf(1.0f + off / s.back, 1e-4f), 1.5f) : 1.0f + 1.5f * off / s.back, down = powf(fmaxf(1.0f - off / (0.48f * s.back), 1e-4f), 1.2f);
        float h = s.high * end * soft_min(up, down, 0.018f);
        sum = cbrtf(sum * sum * sum + h * h * h);
    }
    // Level where the user stands.
    return sum * smooth(14.0f, 60.0f, length(p));
}

FN float3 see(float3 d) {
    float3 o = V(0.0f, EYE, 0.0f), end = mix(sky(normalize(V(d.x, 0.03f, d.z))), srgb(0x8C6468), 0.45f);
    float t = 12.0f, before = t;
    bool dune = false;
    if (d.y < 0.35f) for (int i = 0; i < 900 && t < 1200.0f; i++) {
        float3 p = o + d * t;
        float over = p.y - ground(W(p.x, -p.z));
        if (over < 0.0f) {
            float lo = before, hi = t;
            for (int k = 0; k < 14; k++) { float m = 0.5f * (lo + hi); float3 q = o + d * m; if (q.y < ground(W(q.x, -q.z))) hi = m; else lo = m; }
            t = hi; dune = true;
            break;
        }
        before = t;
        t += fmaxf(over * 0.4f, 0.1f + t * 0.0014f);
    }
    if (!dune && d.y >= 0.0f) return sky(d) + stars(d, 70, 47) + moon(d);
    if (!dune) t = fminf(EYE / -d.y, 1e5f);
    float3 p = o + d * t;
    float2 q = W(p.x, -p.z);
    float e = 0.05f + 0.003f * t, h = ground(q);
    float3 n = normalize(V(h - ground(q + W(e, 0.0f)), e, ground(q + W(0.0f, e)) - h)), w = normalize(west() + V(0.0f, 0.20f, 0.0f));
    float lit = smooth(-0.35f, 0.95f, dot(n, w));
    // The sand at the user's feet is the darkest.
    float3 c = mix(srgb(0x24202A), srgb(0x957562), lit) * mix(0.50f, 1.0f, 1.0f - expf(-t / 28.0f));
    return mix(c, end, 0.85f * (1.0f - expf(-t / 800.0f)));
}
