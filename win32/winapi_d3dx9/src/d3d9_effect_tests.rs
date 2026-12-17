//! The d3d9 tests that run d3dx9_27's effects (fx_2_0 shader bytecode): moved here from the core's
//! d3d9 modules (glsl.rs, gltest.rs, wgsl.rs) when d3dx9 became a crate of its own (deusex-web
//! traces/winsplit/DESIGN.md). This test-only module stands in for the core's `d3d9` (it re-exports
//! it whole), so the tests keep their names (d3d9::glsl::tests::..., d3d9::gltest::...) and the
//! code reaching `crate::d3d9` still gets the core's.

pub use ::winapi::d3d9::*;

pub mod glsl {
    pub use ::winapi::d3d9::glsl::*;

    mod tests {
        use super::super::shader::parse;
        use super::*;

        /// Shader model 3 I/O links by semantic, on real compiled bytecode (an fx_2_0 effect from
        /// vkd3d-shader): COLOR1 in o1/v0, TEXCOORD3 in o2/v1, FOG in o3; texkill on one channel.
        #[test]
        fn sm3_io_by_semantic() {
            use crate::d3dx9_27::fx::{Effect, PT_VERTEXSHADER};
            let fx = Effect::parse(crate::d3dx9_27::tests::TINY3).unwrap();
            let mut seen = 0;
            for o in &fx.objects {
                let Some(p) = o.param else { continue };
                if o.data.len() < 4
                    || !matches!(
                        fx.params[p].ty,
                        PT_VERTEXSHADER | crate::d3dx9_27::fx::PT_PIXELSHADER
                    )
                {
                    continue;
                }
                let sh = parse(&super::super::shader::tokens(&o.data)).unwrap();
                if fx.params[p].ty == PT_VERTEXSHADER {
                    let g = vertex(&sh, VsKey::default()).unwrap().glsl;
                    assert!(g.contains("oPos = oT0;"), "{g}");
                    assert!(g.contains("d3d_c1 = oT1;"), "{g}");
                    assert!(g.contains("d3d_t3 = oT2;"), "{g}");
                    assert!(g.contains("d3d_fog = oT3.x;"), "{g}");
                } else {
                    let g = pixel(&sh, PsKey::default()).unwrap().glsl;
                    assert!(g.contains("v0 = d3d_c1;"), "{g}");
                    assert!(g.contains("v1 = d3d_t3;"), "{g}");
                    assert!(g.contains(".x < 0.0) discard;"), "{g}");
                }
                seen += 1;
            }
            assert_eq!(seen, 2);
        }
    }
}

#[cfg(not(target_family = "wasm"))]
mod gltest {
    use ::winapi::d3d9::gltest::{compile_shader, context};

    /// The shaders of compiled effects (fx_2_0, from vkd3d-shader at ingest): the test effect's,
    /// and with THESEUS_FX_TEST_DIR=<dir>, every *.fxo's there (an effect store: game data).
    #[test]
    fn effect_shaders_compile() {
        use crate::d3dx9_27::fx::{Effect, PT_PIXELSHADER, PT_VERTEXSHADER};
        let Some(gl) = context() else { return };
        let mut effects = vec![("tiny".to_string(), crate::d3dx9_27::tests::TINY.to_vec())];
        if let Some(dir) = envvar::var_os("THESEUS_FX_TEST_DIR") {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                if e.path().extension().is_some_and(|x| x == "fxo") {
                    effects.push((
                        e.path().display().to_string(),
                        std::fs::read(e.path()).unwrap(),
                    ));
                }
            }
        }
        let (mut n, mut failed) = (0, Vec::new());
        for (name, data) in &effects {
            let fx = Effect::parse(data).unwrap_or_else(|e| panic!("{name}: {}", e.0));
            for (id, o) in fx.objects.iter().enumerate() {
                let shader = o
                    .param
                    .is_some_and(|p| matches!(fx.params[p].ty, PT_VERTEXSHADER | PT_PIXELSHADER));
                if !shader || o.data.len() < 4 {
                    continue;
                }
                n += 1;
                if let Err(e) = compile_shader(&gl, &o.data) {
                    failed.push(format!("{name} object {id}: {e}"));
                }
            }
        }
        eprintln!(
            "{n} effect shaders from {} effects compiled, {} failed",
            effects.len(),
            failed.len()
        );
        assert!(failed.is_empty(), "{}", failed.join("\n\n"));
    }
}

pub mod wgsl {
    pub use ::winapi::d3d9::wgsl::*;

    mod tests {
        use super::super::glsl::PsKey;
        use super::super::shader;
        use super::super::shader::{Stage, parse};
        use super::*;

        /// THESEUS_WGSL_OUT=<dir>: write the translations for checking with a WGSL validator (as
        /// the core's wgsl tests do).
        fn save(name: &str, s: &str) {
            if let Ok(dir) = envvar::var("THESEUS_WGSL_OUT") {
                std::fs::write(format!("{dir}/{name}.wgsl"), s).unwrap();
            }
        }

        /// THESEUS_FX_DIR=<dir of compiled effects (.fxo)> [THESEUS_D3D9_DUMP_DIR=<vs-/ps-*.bin>]
        /// THESEUS_WGSL_OUT=<dir>: translate every shader in them (with a few state keys) for a
        /// WGSL validator. Does nothing without THESEUS_FX_DIR.
        #[test]
        fn corpus() {
            use crate::d3dx9_27::fx::{Effect, PT_PIXELSHADER, PT_VERTEXSHADER};
            let Ok(dir) = envvar::var("THESEUS_FX_DIR") else {
                return;
            };
            let mut blobs: Vec<(String, Vec<u8>)> = Vec::new();
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = e.path();
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                let Ok(fx) = Effect::parse(&bytes) else {
                    eprintln!("{}: not an effect", path.display());
                    continue;
                };
                let stem = path.file_stem().unwrap().to_string_lossy().to_string();
                for (k, o) in fx.objects.iter().enumerate() {
                    let Some(p) = o.param else { continue };
                    if o.data.len() >= 4
                        && matches!(fx.params[p].ty, PT_VERTEXSHADER | PT_PIXELSHADER)
                    {
                        blobs.push((format!("{stem}-{k}"), o.data.clone()));
                    }
                }
            }
            if let Ok(d) = envvar::var("THESEUS_D3D9_DUMP_DIR") {
                for e in std::fs::read_dir(&d).unwrap().flatten() {
                    let path = e.path();
                    blobs.push((
                        path.file_stem().unwrap().to_string_lossy().to_string(),
                        std::fs::read(&path).unwrap(),
                    ));
                }
            }
            let (mut n, mut failed) = (0, 0);
            for (name, blob) in &blobs {
                let Ok(sh) = parse(&shader::tokens(blob)) else {
                    failed += 1;
                    continue;
                };
                n += 1;
                match sh.version.stage {
                    Stage::Vertex => {
                        let mut key = VsKey {
                            present: 0xffff,
                            color_inputs: 0,
                            kinds: [0; 16],
                            fixups: [0; 4],
                            clip: 0,
                        };
                        save(&format!("{name}-vs"), &vertex(&sh, key).unwrap().wgsl);
                        key.present = 1;
                        key.kinds[1] = 1;
                        key.color_inputs = 4;
                        save(&format!("{name}-vs2"), &vertex(&sh, key).unwrap().wgsl);
                    }
                    Stage::Pixel => {
                        let mut key = PsKey::default();
                        save(&format!("{name}-ps"), &pixel(&sh, key).unwrap().wgsl);
                        key.common.alpha_func = 5;
                        key.common.fog = 4;
                        key.fixups = [6; 16];
                        save(&format!("{name}-ps2"), &pixel(&sh, key).unwrap().wgsl);
                    }
                }
            }
            eprintln!("corpus: {n} shaders translated, {failed} didn't parse");
        }
    }
}
