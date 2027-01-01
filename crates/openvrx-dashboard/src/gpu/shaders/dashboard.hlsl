// The dashboard's shader programs.  Windows' own compiler makes them when the
// dashboard starts; for Vulkan `cargo shaders` does it beforehand, and has to run
// again after every change here.

Texture2D picture : register(t0);
SamplerState smooth : register(s0);

// egui's shapes.

cbuffer Canvas : register(b0) {
    float2 points;
    float2 unused;
};

struct Corner {
    float4 position : SV_POSITION;
    float2 uv : TEXCOORD0;
    float4 color : COLOR0;
};

Corner shape_vertex(float2 position : POSITION, float2 uv : TEXCOORD0, float4 color : COLOR0) {
    Corner corner;
    corner.position = float4(2.0 * position.x / points.x - 1.0, 1.0 - 2.0 * position.y / points.y, 0.0, 1.0);
    corner.uv = uv;
    corner.color = color;
    return corner;
}

float4 shape_pixel(Corner corner) : SV_TARGET {
    return corner.color * picture.Sample(smooth, corner.uv);
}

// Whole textures.

struct Place {
    float4 position : SV_POSITION;
    float2 uv : TEXCOORD0;
};

// One triangle that covers the target.
Place full_vertex(uint id : SV_VertexID) {
    Place place;
    place.uv = float2((id << 1) & 2, id & 2);
    place.position = float4(place.uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return place;
}

cbuffer Corners : register(b0) {
    float4 corners[4];
};

// Two triangles between four corners.
Place placed_vertex(uint id : SV_VertexID) {
    static const uint order[6] = { 0, 1, 2, 2, 1, 3 };
    uint corner = order[id];
    Place place;
    place.uv = float2(corner & 1, corner >> 1);
    place.position = corners[corner];
    return place;
}

float4 copy_pixel(Place place) : SV_TARGET {
    return picture.Sample(smooth, place.uv);
}

float3 linear_from_srgb(float3 c) {
    return c <= 0.04045 ? c / 12.92 : pow(abs((c + 0.055) / 1.055), 2.4);
}

// From gamma-encoded colours that were multiplied by alpha to linear ones
// that are.  The target encodes them again when it stores them.
float4 to_linear_pixel(Place place) : SV_TARGET {
    float4 c = picture.Load(int3(place.position.xy, 0));
    if (c.a <= 0.0) {
        return 0.0;
    }
    return float4(linear_from_srgb(saturate(c.rgb / c.a)) * c.a, c.a);
}
