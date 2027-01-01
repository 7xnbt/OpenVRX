// Where both eyes' images end: how far they go around their middle before they
// are nothing but black.

Texture2D<float4> left_image : register(t0);
Texture2D<float4> right_image : register(t1);
SamplerState image_sampler : register(s0);

cbuffer Rim : register(b1) {
    // The points to look from: x and y of the left image's, and of the right
    // one's.
    float4 middles;
    // Size of an image in texels.
    float4 texels;
};

// As in the painter.
static const float WAYS = 64.0;
// Closer to the middle nobody asks.
static const float LEAST = 0.15;
static const int STEPS = 128;
// Two steps of a byte above black, in linear light.  Less is noise.
static const float LIGHT = 0.00045;

float light_at(bool right, float2 uv) {
    float3 color = right ? right_image.SampleLevel(image_sampler, uv, 0.0).rgb : left_image.SampleLevel(image_sampler, uv, 0.0).rgb;
    return max(color.r, max(color.g, color.b));
}

// A column for each direction, clockwise from the right, and a row for each
// eye.  0 where there is no light at all.
float rim_ps(Full input) : SV_Target {
    bool right = input.position.y > 1.0;
    float2 middle = right ? middles.zw : middles.xy;
    float angle = floor(input.position.x) / WAYS * 6.28318531;
    float2 way = float2(cos(angle), sin(angle));
    // To the image's own edge.
    float2 room = (way > 0.0 ? 1.0 - middle : middle) / max(abs(way), 1e-6);
    float whole = min(room.x, room.y);
    float dark = whole;
    float lit = 0.0;
    [loop] for (int n = 0; n <= STEPS; n++) {
        float at = lerp(whole, LEAST, float(n) / STEPS);
        if (light_at(right, middle + way * at) > LIGHT) {
            lit = at;
            break;
        }
        dark = at;
    }
    [branch] if (lit > 0.0) {
        [loop] for (int part = 0; part < 4; part++) {
            float at = (lit + dark) * 0.5;
            if (light_at(right, middle + way * at) > LIGHT) {
                lit = at;
            } else {
                dark = at;
            }
        }
    }
    return lit;
}
