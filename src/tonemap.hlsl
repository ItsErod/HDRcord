// HDRcord HDR-to-SDR tone mapping. Direct port of src/tonemap.rs.

cbuffer ToneMapConstants : register(b0)
{
    float SdrWhiteNits;
    float SourcePeakNits;
    float Exposure;
    float Saturation;
    int Mode;
    int Hdr;
    float2 Padding;
};

Texture2D SourceTex : register(t0);
SamplerState SourceSamp : register(s0);

struct VSOut
{
    float4 pos : SV_Position;
    float2 uv : TEXCOORD0;
};

VSOut vs_main(uint id : SV_VertexID)
{
    VSOut o;
    float2 uv = float2((id << 1) & 2, id & 2);
    o.uv = uv;
    o.pos = float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}

float PqEncodeNits(float nits)
{
    float y = saturate(nits / 10000.0);
    const float m1 = 2610.0 / 16384.0;
    const float m2 = 2523.0 / 4096.0 * 128.0;
    const float c1 = 3424.0 / 4096.0;
    const float c2 = 2413.0 / 4096.0 * 32.0;
    const float c3 = 2392.0 / 4096.0 * 32.0;
    float ym1 = pow(y, m1);
    return pow((c1 + c2 * ym1) / (1.0 + c3 * ym1), m2);
}

float PqDecodeNits(float pq)
{
    float n = saturate(pq);
    const float m1 = 2610.0 / 16384.0;
    const float m2 = 2523.0 / 4096.0 * 128.0;
    const float c1 = 3424.0 / 4096.0;
    const float c2 = 2413.0 / 4096.0 * 32.0;
    const float c3 = 2392.0 / 4096.0 * 32.0;
    float np = pow(n, 1.0 / m2);
    float linearValue = pow(max(np - c1, 0.0) / max(c2 - c3 * np, 1e-6), 1.0 / m1);
    return linearValue * 10000.0;
}

float Bt2390Eetf(float nits, float sourcePeakNits, float targetPeakNits)
{
    float sourcePeak = max(max(sourcePeakNits, targetPeakNits), 1.0);
    float targetPeak = max(targetPeakNits, 1.0);
    if (sourcePeak <= targetPeak + 0.01)
    {
        return clamp(nits, 0.0, targetPeak);
    }

    float srcPq = PqEncodeNits(sourcePeak);
    float dstPq = PqEncodeNits(targetPeak);
    float e = PqEncodeNits(max(nits, 0.0));
    float ks = clamp(1.5 * dstPq - 0.5 * srcPq, 0.0, dstPq);

    float mappedPq;
    if (e < ks)
    {
        mappedPq = e;
    }
    else if (srcPq <= ks + 1e-6)
    {
        mappedPq = dstPq;
    }
    else
    {
        float t = saturate((e - ks) / (srcPq - ks));
        float t2 = t * t;
        float t3 = t2 * t;
        mappedPq = (2.0 * t3 - 3.0 * t2 + 1.0) * ks
            + (t3 - 2.0 * t2 + t) * (srcPq - ks)
            + (-2.0 * t3 + 3.0 * t2) * dstPq;
    }

    return clamp(PqDecodeNits(mappedPq), 0.0, targetPeak);
}

float ReinhardExtended(float x, float peak)
{
    float p = max(peak, 1.0);
    float v = max(x, 0.0);
    return saturate(v * (1.0 + v / (p * p)) / (1.0 + v));
}

float AcesFitted(float x)
{
    float v = max(x, 0.0);
    const float a = 2.51;
    const float b = 0.03;
    const float c = 2.43;
    const float d = 0.59;
    const float e = 0.14;
    return saturate((v * (a * v + b)) / (v * (c * v + d) + e));
}

float SrgbEncode(float linearValue)
{
    float x = saturate(linearValue);
    return (x <= 0.0031308) ? (12.92 * x) : (1.055 * pow(x, 1.0 / 2.4) - 0.055);
}

float SrgbDecode(float encoded)
{
    float x = saturate(encoded);
    return (x <= 0.04045) ? (x / 12.92) : pow((x + 0.055) / 1.055, 2.4);
}

float3 ApplySaturation(float3 rgb, float saturation)
{
    float luma = dot(rgb, float3(0.2126, 0.7152, 0.0722));
    return luma + (rgb - luma) * saturation;
}

float3 MapHdr(float3 scrgb)
{
    float sdrWhite = max(SdrWhiteNits, 80.0);
    float sourcePeak = max(max(SourcePeakNits, sdrWhite), 80.0);
    float exposure = clamp(Exposure, 0.1, 4.0);
    float3 nits = max(scrgb, 0.0) * 80.0 * exposure;
    float3 mappedNits;

    if (Mode == 1)
    {
        float peak = max(sourcePeak / sdrWhite, 1.0);
        float3 x = nits / sdrWhite;
        float3 shaped = x / (1.0 + x / (peak * 1.6));
        float white = max(AcesFitted(0.85), 1e-4);
        mappedNits = float3(
            AcesFitted(shaped.r * 0.85),
            AcesFitted(shaped.g * 0.85),
            AcesFitted(shaped.b * 0.85)) / white * sdrWhite;
    }
    else if (Mode == 2)
    {
        float peak = max(sourcePeak / sdrWhite, 1.0);
        float3 x = nits / sdrWhite;
        mappedNits = float3(
            ReinhardExtended(x.r, peak),
            ReinhardExtended(x.g, peak),
            ReinhardExtended(x.b, peak)) * sdrWhite;
    }
    else
    {
        float peakIn = max(nits.r, max(nits.g, nits.b));
        if (peakIn <= 1e-6)
        {
            mappedNits = 0.0;
        }
        else
        {
            float peakOut = Bt2390Eetf(peakIn, sourcePeak, sdrWhite);
            mappedNits = nits * (peakOut / peakIn);
        }
    }

    return saturate(mappedNits / sdrWhite);
}

float4 ps_main(VSOut input) : SV_Target
{
    float4 sample = SourceTex.Sample(SourceSamp, input.uv);
    float3 linearRgb;
    if (Hdr != 0)
    {
        linearRgb = MapHdr(sample.rgb);
    }
    else
    {
        linearRgb = float3(SrgbDecode(sample.r), SrgbDecode(sample.g), SrgbDecode(sample.b));
        linearRgb = saturate(linearRgb * clamp(Exposure, 0.1, 4.0));
    }

    linearRgb = saturate(ApplySaturation(linearRgb, clamp(Saturation, 0.0, 2.0)));
    return float4(SrgbEncode(linearRgb.r), SrgbEncode(linearRgb.g), SrgbEncode(linearRgb.b), 1.0);
}
