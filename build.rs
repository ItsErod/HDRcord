fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        use embed_manifest::manifest::{DpiAwareness, HeapType};
        embed_manifest::embed_manifest(
            embed_manifest::new_manifest("HDRcord.App")
                .version(1, 0, 0, 0)
                .dpi_awareness(DpiAwareness::PerMonitorV2)
                .heap_type(HeapType::SegmentHeap),
        )
        .expect("unable to embed Windows manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/tonemap.hlsl");
}
