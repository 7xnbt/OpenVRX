// What happens to a finished eye image.

Texture2D<float4> eye_image : register(t0);
SamplerState eye_sampler : register(s0);

cbuffer Final : register(b1) {
    // Copies: the part of the image to show, as u0, v0, width and height,
    // for the target's rectangle given by `into`: x, y, 1/width, 1/height.
    float4 from;
    float4 into;
    // A plain colour, already multiplied by its alpha; or the weight of a
    // blended image in w.
    float4 paint;
    // Size of the image in texels.
    float4 texels;
};

struct Lens {
    float4 position : SV_Position;
    float2 red : TEXCOORD0;
    float2 green : TEXCOORD1;
    float2 blue : TEXCOORD2;
};

Lens lens_vs(float2 at : POSITION, float2 red : TEXCOORD0, float2 green : TEXCOORD1, float2 blue : TEXCOORD2) {
    Lens output;
    output.position = float4(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
    output.red = red;
    output.green = green;
    output.blue = blue;
    return output;
}

// The sampler gives black outside the image.
float3 through_lens(Lens input) {
    return float3(eye_image.SampleLevel(eye_sampler, input.red, 0.0).r, eye_image.SampleLevel(eye_sampler, input.green, 0.0).g,
                  eye_image.SampleLevel(eye_sampler, input.blue, 0.0).b);
}

float4 lens_ps(Lens input) : SV_Target {
    return float4(through_lens(input), 1.0);
}

float4 lens_graded_ps(Lens input) : SV_Target {
    return float4(graded(through_lens(input), input.position.xy), 1.0);
}

// The part of the panel the lens can't show, as triangles in 0..1.
float4 hidden_vs(float2 at : POSITION) : SV_Position {
    return float4(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
}

// A copy in another size.
float3 copied(Full input) {
    float2 at = (input.position.xy - into.xy) * into.zw;
    float2 pixel = from.zw * into.zw;
    float2 steps = clamp(ceil(pixel * texels.xy * 0.75), 1.0, 4.0);
    float2 uv = from.xy + at * from.zw;
    float3 sum = 0.0;
    [loop] for (float y = 0.5; y < steps.y; y += 1.0) {
        [loop] for (float x = 0.5; x < steps.x; x += 1.0) {
            sum += eye_image.SampleLevel(eye_sampler, uv + pixel * (float2(x, y) / steps - 0.5), 0.0).rgb;
        }
    }
    return sum / (steps.x * steps.y);
}

float4 copy_ps(Full input) : SV_Target {
    return float4(copied(input), 1.0);
}

float4 copy_graded_ps(Full input) : SV_Target {
    return float4(graded(copied(input), input.position.xy), 1.0);
}

// An image of the same size, with a weight.
float4 blend_ps(Full input) : SV_Target {
    return float4(eye_image.Load(int3(input.position.xy, 0)).rgb * paint.w, paint.w);
}

float4 color_ps(Full input) : SV_Target {
    return paint;
}
