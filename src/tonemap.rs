//! CPU reference implementations of the HDRcord HDR-to-SDR tone mappers.
//! The HLSL pixel shader is a direct port of these functions.

pub const SCRGB_NITS_PER_UNIT: f32 = 80.0;
pub const DEFAULT_SOURCE_PEAK_NITS: f32 = 1000.0;
pub const MIN_SOURCE_PEAK_NITS: f32 = 80.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToneMapMode {
    Bt2390 = 0,
    Aces = 1,
    Reinhard = 2,
}

impl ToneMapMode {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Aces,
            2 => Self::Reinhard,
            _ => Self::Bt2390,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ToneMapParams {
    pub mode: ToneMapMode,
    pub sdr_white_nits: f32,
    pub source_peak_nits: f32,
    pub exposure: f32,
    pub saturation: f32,
    pub hdr: bool,
}

impl Default for ToneMapParams {
    fn default() -> Self {
        Self {
            mode: ToneMapMode::Bt2390,
            sdr_white_nits: 80.0,
            source_peak_nits: DEFAULT_SOURCE_PEAK_NITS,
            exposure: 1.0,
            saturation: 1.0,
            hdr: true,
        }
    }
}

pub fn sdr_white_level_to_nits(sdr_white_level: u32) -> f32 {
    (sdr_white_level as f32) / 1000.0 * 80.0
}

pub fn scrgb_scale_from_sdr_white_nits(sdr_white_nits: f32) -> f32 {
    (sdr_white_nits / SCRGB_NITS_PER_UNIT).max(0.01)
}

pub fn pq_encode_nits(nits: f32) -> f32 {
    let y = (nits / 10000.0).clamp(0.0, 1.0);
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let ym1 = y.powf(m1);
    ((c1 + c2 * ym1) / (1.0 + c3 * ym1)).powf(m2)
}

pub fn pq_decode_nits(pq: f32) -> f32 {
    let n = pq.clamp(0.0, 1.0);
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let np = n.powf(1.0 / m2);
    let linear = ((np - c1).max(0.0) / (c2 - c3 * np).max(1e-6)).powf(1.0 / m1);
    linear * 10000.0
}

/// BT.2390 EETF operating on absolute nits. Maps [0, source_peak] into [0, target_peak].
pub fn bt2390_eetf_nits(nits: f32, source_peak_nits: f32, target_peak_nits: f32) -> f32 {
    let source_peak = source_peak_nits.max(target_peak_nits).max(1.0);
    let target_peak = target_peak_nits.max(1.0);
    if source_peak <= target_peak + 0.01 {
        return nits.clamp(0.0, target_peak);
    }

    let src_pq = pq_encode_nits(source_peak);
    let dst_pq = pq_encode_nits(target_peak);
    let e = pq_encode_nits(nits.max(0.0));
    let ks = (1.5 * dst_pq - 0.5 * src_pq).clamp(0.0, dst_pq);

    let mapped_pq = if e < ks {
        e
    } else if src_pq <= ks + 1e-6 {
        dst_pq
    } else {
        let t = ((e - ks) / (src_pq - ks)).clamp(0.0, 1.0);
        let t2 = t * t;
        let t3 = t2 * t;
        (2.0 * t3 - 3.0 * t2 + 1.0) * ks
            + (t3 - 2.0 * t2 + t) * (src_pq - ks)
            + (-2.0 * t3 + 3.0 * t2) * dst_pq
    };

    pq_decode_nits(mapped_pq).clamp(0.0, target_peak)
}

pub fn reinhard_extended(x: f32, peak: f32) -> f32 {
    let p = peak.max(1.0);
    let v = x.max(0.0);
    let mapped = v * (1.0 + v / (p * p)) / (1.0 + v);
    mapped.clamp(0.0, 1.0)
}

pub fn aces_fitted(x: f32) -> f32 {
    let v = x.max(0.0);
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    ((v * (a * v + b)) / (v * (c * v + d) + e)).clamp(0.0, 1.0)
}

pub fn srgb_encode(linear: f32) -> f32 {
    let x = linear.clamp(0.0, 1.0);
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

pub fn srgb_decode(encoded: f32) -> f32 {
    let x = encoded.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn apply_saturation(rgb: [f32; 3], saturation: f32) -> [f32; 3] {
    let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    [
        luma + (rgb[0] - luma) * saturation,
        luma + (rgb[1] - luma) * saturation,
        luma + (rgb[2] - luma) * saturation,
    ]
}

fn map_linear_rgb(rgb: [f32; 3], params: &ToneMapParams) -> [f32; 3] {
    let sdr_white = params.sdr_white_nits.max(80.0);
    let source_peak = params
        .source_peak_nits
        .max(sdr_white)
        .max(MIN_SOURCE_PEAK_NITS);
    let exposure = params.exposure.clamp(0.1, 4.0);

    let nits = [
        rgb[0].max(0.0) * SCRGB_NITS_PER_UNIT * exposure,
        rgb[1].max(0.0) * SCRGB_NITS_PER_UNIT * exposure,
        rgb[2].max(0.0) * SCRGB_NITS_PER_UNIT * exposure,
    ];

    let mapped_nits = match params.mode {
        ToneMapMode::Bt2390 => {
            let peak_in = nits[0].max(nits[1]).max(nits[2]);
            if peak_in <= 1e-6 {
                [0.0, 0.0, 0.0]
            } else {
                let peak_out = bt2390_eetf_nits(peak_in, source_peak, sdr_white);
                let scale = peak_out / peak_in;
                [nits[0] * scale, nits[1] * scale, nits[2] * scale]
            }
        }
        ToneMapMode::Aces => {
            let peak = (source_peak / sdr_white).max(1.0);
            let mut out = [0.0; 3];
            for i in 0..3 {
                let x = nits[i] / sdr_white;
                // Pre-scale so SDR paper white stays near 1.0 after the ACES curve.
                let shaped = x / (1.0 + x / (peak * 1.6));
                out[i] = aces_fitted(shaped * 0.85) / aces_fitted(0.85).max(1e-4) * sdr_white;
            }
            out
        }
        ToneMapMode::Reinhard => {
            let peak = (source_peak / sdr_white).max(1.0);
            let mut out = [0.0; 3];
            for i in 0..3 {
                let x = nits[i] / sdr_white;
                out[i] = reinhard_extended(x, peak) * sdr_white;
            }
            out
        }
    };

    [
        (mapped_nits[0] / sdr_white).clamp(0.0, 1.0),
        (mapped_nits[1] / sdr_white).clamp(0.0, 1.0),
        (mapped_nits[2] / sdr_white).clamp(0.0, 1.0),
    ]
}

/// Convert one captured pixel into Rec.709 sRGB SDR.
/// HDR input is linear scRGB (1.0 = 80 nits). SDR input is encoded BGRA/sRGB in 0..1.
pub fn tonemap_pixel(input: [f32; 3], params: &ToneMapParams) -> [f32; 3] {
    let linear = if params.hdr {
        input
    } else {
        [
            srgb_decode(input[0]),
            srgb_decode(input[1]),
            srgb_decode(input[2]),
        ]
    };

    let mapped = if params.hdr {
        map_linear_rgb(linear, params)
    } else {
        [
            (linear[0] * params.exposure).clamp(0.0, 1.0),
            (linear[1] * params.exposure).clamp(0.0, 1.0),
            (linear[2] * params.exposure).clamp(0.0, 1.0),
        ]
    };

    let saturated = apply_saturation(mapped, params.saturation.clamp(0.0, 2.0));
    [
        srgb_encode(saturated[0]),
        srgb_encode(saturated[1]),
        srgb_encode(saturated[2]),
    ]
}

pub fn shader_source() -> &'static str {
    include_str!("tonemap.hlsl")
}
