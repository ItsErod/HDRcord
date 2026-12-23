use hdrcord::tonemap::{
    aces_fitted, bt2390_eetf_nits, pq_decode_nits, pq_encode_nits, reinhard_extended,
    scrgb_scale_from_sdr_white_nits, sdr_white_level_to_nits, srgb_decode, srgb_encode,
    tonemap_pixel, ToneMapMode, ToneMapParams,
};

#[test]
fn sdr_white_level_1000_is_80_nits() {
    assert!((sdr_white_level_to_nits(1000) - 80.0).abs() < 1e-4);
    assert!((sdr_white_level_to_nits(2500) - 200.0).abs() < 1e-4);
    assert!((scrgb_scale_from_sdr_white_nits(160.0) - 2.0).abs() < 1e-4);
}

#[test]
fn pq_roundtrip_is_stable() {
    for nits in [0.0, 1.0, 80.0, 100.0, 203.0, 1000.0, 4000.0] {
        let back = pq_decode_nits(pq_encode_nits(nits));
        let tol = (nits * 0.002).max(0.05);
        assert!(
            (back - nits).abs() <= tol,
            "PQ roundtrip failed for {nits}: got {back}"
        );
    }
}

#[test]
fn bt2390_is_identity_below_the_knee_and_hits_target_peak() {
    let source = 1000.0;
    let target = 200.0;
    let mid = bt2390_eetf_nits(80.0, source, target);
    assert!((mid - 80.0).abs() < 1.5, "midtones should stay near identity, got {mid}");

    let peak = bt2390_eetf_nits(source, source, target);
    assert!(
        (peak - target).abs() < 2.0,
        "source peak should map to target peak, got {peak}"
    );

    let over = bt2390_eetf_nits(1500.0, source, target);
    assert!(over <= target + 0.5);
}

#[test]
fn bt2390_is_monotonic() {
    let mut prev = 0.0;
    for i in 0..=200 {
        let nits = i as f32 * 5.0;
        let mapped = bt2390_eetf_nits(nits, 1000.0, 200.0);
        assert!(mapped + 1e-3 >= prev, "BT.2390 dipped at {nits}");
        prev = mapped;
    }
}

#[test]
fn sdr_paper_white_maps_near_one_for_bt2390() {
    let params = ToneMapParams {
        mode: ToneMapMode::Bt2390,
        sdr_white_nits: 200.0,
        source_peak_nits: 1000.0,
        exposure: 1.0,
        saturation: 1.0,
        hdr: true,
    };
    // scRGB 2.5 = 200 nits when 1.0 = 80 nits.
    let out = tonemap_pixel([2.5, 2.5, 2.5], &params);
    // BT.2390 begins a gentle rolloff before the target peak, so paper white lands
    // slightly under 1.0 while leaving headroom for HDR highlights.
    assert!(out[0] > 0.85 && out[0] <= 1.0, "paper white mapped to {}", out[0]);
}

#[test]
fn hdr_highlights_compress_below_clip() {
    let params = ToneMapParams {
        mode: ToneMapMode::Bt2390,
        sdr_white_nits: 200.0,
        source_peak_nits: 1000.0,
        exposure: 1.0,
        saturation: 1.0,
        hdr: true,
    };
    let paper = tonemap_pixel([2.5, 2.5, 2.5], &params);
    let highlight = tonemap_pixel([10.0, 10.0, 10.0], &params);
    assert!(highlight[0] <= 1.0);
    assert!(highlight[0] + 1e-3 >= paper[0]);
}

#[test]
fn reinhard_and_aces_stay_in_range() {
    assert!(reinhard_extended(0.0, 8.0) == 0.0);
    assert!(reinhard_extended(8.0, 8.0) <= 1.0);
    assert!(aces_fitted(0.0) == 0.0);
    assert!(aces_fitted(16.0) <= 1.0);

    for mode in [ToneMapMode::Aces, ToneMapMode::Reinhard] {
        let params = ToneMapParams {
            mode,
            sdr_white_nits: 160.0,
            source_peak_nits: 1000.0,
            exposure: 1.0,
            saturation: 1.0,
            hdr: true,
        };
        let out = tonemap_pixel([8.0, 4.0, 1.0], &params);
        for c in out {
            assert!((0.0..=1.0).contains(&c), "{mode:?} produced {c}");
        }
    }
}

#[test]
fn srgb_roundtrip() {
    for x in [0.0, 0.02, 0.18, 0.5, 1.0] {
        let back = srgb_decode(srgb_encode(x));
        assert!((back - x).abs() < 1e-4);
    }
}

#[test]
fn shader_source_contains_all_operators() {
    let src = hdrcord::tonemap::shader_source();
    assert!(src.contains("Bt2390Eetf"));
    assert!(src.contains("AcesFitted"));
    assert!(src.contains("ReinhardExtended"));
    assert!(src.contains("ps_main"));
    assert!(!src.contains('\u{2014}'));
}
