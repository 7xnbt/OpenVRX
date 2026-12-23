// Render models of controllers, trackers and base stations.

Texture2D<float4> skin : register(t0);
SamplerState skin_sampler : register(s0);

cbuffer Model : register(b1) {
    // From the model's space to the tracking space.
    float4x4 room_from_model;
    float4 diffuse;          // w: opacity
    float4 shine;            // strength, sharpness; z: 1 with a texture, w: 1 with vertex colours
    float4 light_direction;  // in the tracking space
    float4 light_color;
    float4 from_above;       // light of the sky
    float4 from_below;       // light of the ground
    float4 eye;              // in the tracking space
};

struct Vertex {
    float3 position : POSITION;
    float3 normal : NORMAL;
    float2 uv : TEXCOORD;
    float3 color : COLOR;
};

struct Point {
    float4 position : SV_Position;
    float3 at : TEXCOORD0;
    float3 normal : TEXCOORD1;
    float2 uv : TEXCOORD2;
    float3 color : TEXCOORD3;
};

Point model_vs(Vertex input) {
    Point output;
    float4 at = mul(room_from_model, float4(input.position, 1.0));
    output.position = mul(clip_from_room, at);
    output.at = at.xyz;
    output.normal = mul((float3x3)room_from_model, input.normal);
    output.uv = input.uv;
    output.color = input.color;
    return output;
}

float4 model_ps(Point input, bool front : SV_IsFrontFace) : SV_Target {
    float4 base = diffuse;
    if (shine.w > 0.5) {
        base.rgb = input.color;
    }
    if (shine.z > 0.5) {
        float4 t = skin.Sample(skin_sampler, input.uv);
        base = float4(t.rgb, base.a * t.a);
    }
    float3 v = normalize(eye.xyz - input.at);
    // Models can have normals that are missing or cancel out in the middle of
    // a triangle.  What becomes of dividing by their length is up to the card.
    float size = length(input.normal);
    float3 n = size > 1e-6 ? input.normal / size : v;
    // Some models have their triangles turned around, some normals too.
    n = dot(n, v) < -0.2 ? -n : n;
    float3 around = lerp(from_below.rgb, from_above.rgb, n.y * 0.5 + 0.5);
    float lit = saturate(dot(n, light_direction.xyz));
    float spot = pow(saturate(dot(n, normalize(v + light_direction.xyz))), max(shine.y, 1.0)) * shine.x;
    float3 c = base.rgb * (around * 0.62 + light_color.rgb * lit * 0.9) + light_color.rgb * spot * 0.6;
    return float4(toned(c) * base.a, base.a);
}
