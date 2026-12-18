// Original DeskBloom scene: a warm orbital flower turning in the dark.
cbuffer DeskBloomUniforms : register(b0) {
    float4 viewport;
    float4 tint;
    float4 audio;
    float4 geometry;
    float4 mouse;
};

struct Varyings {
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

float smooth_ordered(float edge0, float edge1, float x) {
    float t = saturate((x - edge0) / (edge1 - edge0));
    return t * t * (3.0 - 2.0 * t);
}

float smooth_safe(float edge0, float edge1, float x) {
    return edge0 <= edge1
        ? smooth_ordered(edge0, edge1, x)
        : 1.0 - smooth_ordered(edge1, edge0, x);
}

float petal(float2 p, float a, float t) {
    float angle = atan2(p.y, p.x) - a;
    float radius = length(p);
    float lobe = 0.22 + 0.12 * cos(5.0 * angle + t * 0.24);
    return smooth_safe(lobe, lobe - 0.09, radius);
}

float4 fs_main(Varyings input) : SV_Target {
    float2 p = (input.uv - 0.5) * float2(viewport.w, 1.0);
    float t = viewport.z * 0.18;
    float a = atan2(p.y, p.x);
    float r = length(p);
    float orbit = abs(r - (0.30 + 0.035 * sin(a * 3.0 + t)));
    float ring = exp(-orbit * 90.0);
    float bloom = petal(p, t * 0.1, t);
    float center = exp(-r * r * 180.0);
    float shade = smooth_safe(0.9, 0.0, r);
    float3 bg = lerp(float3(0.025, 0.022, 0.055), float3(0.11, 0.045, 0.12), shade);
    float3 petals = float3(0.85, 0.28, 0.52) * bloom * 0.55;
    float3 gold = float3(1.0, 0.70, 0.32) * (ring * 0.70 + center);
    float3 color = max(bg + petals + gold, 0.0) * tint.rgb;
    return float4(color, 1.0);
}
