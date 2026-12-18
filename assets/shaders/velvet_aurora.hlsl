// Original DeskBloom scene: quiet ribbons moving across a midnight sky.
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

float hash21(float2 p) {
    return frac(sin(dot(p, float2(127.1, 311.7))) * 43758.5453);
}

float4 fs_main(Varyings input) : SV_Target {
    float2 uv = input.uv;
    float2 p = (uv - 0.5) * float2(viewport.w, 1.0);
    float t = viewport.z * 0.11;
    float wave1 = p.y - 0.18 * sin(p.x * 2.3 + t) - 0.12 * cos(p.x * 4.2 - t * 1.7);
    float wave2 = p.y + 0.05 - 0.15 * sin(p.x * 1.7 - t * 1.2);
    float ribbon1 = exp(-abs(wave1) * 8.0);
    float ribbon2 = exp(-abs(wave2) * 11.0);
    float stars = step(0.997, frac(sin(dot(floor(uv * viewport.xy / 3.0), float2(127.1, 311.7))) * 43758.5453));
    float3 sky = lerp(float3(0.012, 0.023, 0.055), float3(0.055, 0.035, 0.12), smooth_safe(-0.4, 0.6, p.y));
    float3 aurora = float3(0.16, 0.88, 0.64) * ribbon1 + float3(0.40, 0.34, 0.95) * ribbon2 * 0.72;
    aurora *= 0.55 + 0.45 * sin(p.x * 5.0 + t * 2.0);
    sky += aurora + float3(0.65, 0.82, 1.0) * stars * 0.8;
    return float4(max(sky, 0.0) * tint.rgb, 1.0);
}
