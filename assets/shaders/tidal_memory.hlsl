// Original DeskBloom scene: slow bioluminescent currents in deep water.
cbuffer DeskBloomUniforms : register(b0) {
    float4 viewport; // xy = pixels, z = seconds, w = aspect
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

float hash21(float2 p) {
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

float4 fs_main(Varyings input) : SV_Target {
    float2 uv = input.uv;
    float2 p = (uv - 0.5) * float2(viewport.w, 1.0);
    float t = viewport.z * 0.12;
    float current = sin(p.y * 7.0 + sin(p.x * 4.0 + t) * 1.6 - t);
    current += 0.45 * sin(p.x * 10.0 - p.y * 5.0 + t * 1.4);
    float light = exp(-abs(p.y - 0.12 * sin(p.x * 3.0 + t)) * 5.0);
    float glow = smooth_safe(0.15, 1.25, current + light * 0.8);
    float3 deep = float3(0.018, 0.055, 0.075);
    float3 teal = float3(0.05, 0.32, 0.33);
    float3 mint = float3(0.30, 0.88, 0.72);
    float3 color = lerp(deep, teal, glow * 0.82);
    color += mint * light * smooth_safe(0.4, 1.4, current) * 0.28;
    float grain = (hash21(floor(uv * viewport.xy)) - 0.5) * 0.018;
    color = max(color + grain, 0.0) * tint.rgb;
    return float4(color, 1.0);
}
