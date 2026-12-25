// Wine: dlls/d3d9/tests/visual.c (test_srgb_clear, stretchrect_test, test_format_conversion,
// test_post_pixelshader_blending, test_depthbias)
use super::*;

#[test]
fn srgb_clear_color_conversion() {
    assert_eq!(glbackend::srgb_d3dcolor(0x7f7f_7f7f), 0x7fbb_bbbb);
    assert_eq!(glbackend::srgb_d3dcolor(0xff00_0000), 0xff00_0000);
    assert_eq!(glbackend::srgb_d3dcolor(0xffff_ffff), 0xffff_ffff);
}

#[test]
fn format_conversion_matches_d3d9_rules() {
    use format::fmt::*;
    const YUY2: u32 = fourcc(b"YUY2");
    assert_eq!(check_format_conversion(0, X8R8G8B8, A8R8G8B8), S_OK);
    assert_eq!(check_format_conversion(0, A8R8G8B8, X8R8G8B8), S_OK);
    assert_eq!(check_format_conversion(0, R5G6B5, X8R8G8B8), S_OK);
    assert_eq!(check_format_conversion(0, YUY2, X8R8G8B8), S_OK);
    assert_eq!(check_format_conversion(0, YUY2, R5G6B5), S_OK);
    assert_eq!(check_format_conversion(0, L8, L8), S_OK);
    assert_eq!(check_format_conversion(0, 200, 200), S_OK);

    assert_eq!(check_format_conversion(0, R32F, R16F), D3DERR_NOTAVAILABLE);
    assert_eq!(
        check_format_conversion(0, X8R8G8B8, L8),
        D3DERR_NOTAVAILABLE
    );
    assert_eq!(check_format_conversion(0, L8, A8), D3DERR_NOTAVAILABLE);
    assert_eq!(
        check_format_conversion(1, X8R8G8B8, A8R8G8B8),
        D3DERR_INVALIDCALL
    );
}

#[test]
fn stretch_rect_rejects_flipped_rects_bad_filters_and_plain_scaling() {
    let mut ctx = crate::test_util::context();
    let (s32, s64, dst64) = (0x9400_0001, 0x9400_0002, 0x9400_0003);
    {
        let mut st = lock();
        st.objects.insert(
            s32,
            surface(32, 32, format::fmt::A8R8G8B8, 0, D3DPOOL_DEFAULT, 0),
        );
        st.objects.insert(
            s64,
            surface(64, 64, format::fmt::A8R8G8B8, 0, D3DPOOL_DEFAULT, 0),
        );
        st.objects.insert(
            dst64,
            surface(64, 64, format::fmt::A8R8G8B8, 0, D3DPOOL_DEFAULT, 0),
        );
    }
    let flipy = 0x2000;
    let normal = 0x2020;
    ctx.memory.write::<[i32; 4]>(flipy, [0, 64, 64, 0]);
    ctx.memory.write::<[i32; 4]>(normal, [0, 0, 64, 64]);

    // Flipped rect rejected.
    assert_eq!(
        IDirect3DDevice9::StretchRect(&mut ctx, 0, s64, flipy, dst64, normal, 0),
        D3DERR_INVALIDCALL
    );
    // Invalid filter (D3DTEXF_ANISOTROPIC = 3) rejected.
    assert_eq!(
        IDirect3DDevice9::StretchRect(&mut ctx, 0, s64, 0, dst64, 0, 3),
        D3DERR_INVALIDCALL
    );
    // Plain-to-plain scaling (32x32 -> 64x64) rejected.
    assert_eq!(
        IDirect3DDevice9::StretchRect(&mut ctx, 0, s32, 0, dst64, 0, 0),
        D3DERR_INVALIDCALL
    );

    let mut st = lock();
    st.objects.remove(&s32);
    st.objects.remove(&s64);
    st.objects.remove(&dst64);
}

#[test]
fn gl_allows_float32_blending_and_d32_uses_fixed_point_depth() {
    use format::fmt::*;
    // GL supports POSTPIXELSHADER_BLENDING on R32F; WebGPU refuses it.
    assert_eq!(
        check_format(
            0,
            X8R8G8B8,
            usage_bits::RENDERTARGET | usage_bits::QUERY_POSTPIXELSHADER_BLENDING,
            3,
            R32F,
            false,
        ),
        S_OK
    );
    assert_eq!(
        check_format(
            0,
            X8R8G8B8,
            usage_bits::RENDERTARGET | usage_bits::QUERY_POSTPIXELSHADER_BLENDING,
            3,
            R32F,
            true,
        ),
        D3DERR_NOTAVAILABLE
    );
    // D3DFMT_D32 maps to fixed-point GL_DEPTH_COMPONENT24 so depth bias is linear.
    assert_eq!(
        format::gl_format(D32).unwrap().internal,
        format::GL_DEPTH_COMPONENT24
    );
}

#[test]
fn float_hdr_rt_clear_skips_srgb_encoding() {
    use format::fmt::*;
    let mut st = State::default();
    st.render_states.resize(256, 0);
    st.render_states[194] = 1; // D3DRS_SRGBWRITEENABLE = TRUE
    let unorm = 0x9400_0010;
    let r16f = 0x9400_0011;
    let rgba16f = 0x9400_0012;
    let r32f = 0x9400_0013;
    let rgba32f = 0x9400_0014;
    for (h, fmt) in [
        (unorm, A8R8G8B8),
        (r16f, R16F),
        (rgba16f, A16B16G16R16F),
        (r32f, R32F),
        (rgba32f, A32B32G32R32F),
    ] {
        st.objects.insert(
            h,
            surface(16, 16, fmt, D3DUSAGE_RENDERTARGET, D3DPOOL_DEFAULT, 0),
        );
    }
    let raw = 0x7f7f_7f7f;
    assert_eq!(
        glbackend::clear_color_for_rt(&st, unorm, raw),
        glbackend::srgb_d3dcolor(raw)
    );
    for h in [r16f, rgba16f, r32f, rgba32f] {
        assert_eq!(
            glbackend::clear_color_for_rt(&st, h, raw),
            raw,
            "float HDR RT {h:#x} must not be sRGB-encoded on Clear"
        );
    }
}

#[test]
fn pipeline_cache_hit_rechecks_depth_bias_scale_when_bias_active() {
    let mut k = pipeline::PipelineKey {
        depth: pipeline::Depth {
            func: None,
            write: false,
        },
        blend: None,
        cull: 1,
        color_mask: 0xf,
        stencil: None,
        bias: None,
    };
    // With no bias, a depth_scale change is still a cache hit.
    assert!(glbackend::pipeline_cache_hit(
        Some(k),
        k,
        1.0f32.to_bits(),
        256.0
    ));
    // With bias active, a depth_scale change must miss so glPolygonOffset updates.
    k.bias = Some(pipeline::DepthBias {
        slope: 0,
        bias: (-0.001f32).to_bits(),
        steps: false,
    });
    assert!(glbackend::pipeline_cache_hit(
        Some(k),
        k,
        1.0f32.to_bits(),
        1.0
    ));
    assert!(!glbackend::pipeline_cache_hit(
        Some(k),
        k,
        1.0f32.to_bits(),
        256.0
    ));
}

#[test]
fn stretch_rect_ds_to_ds_rejects_mismatched_formats() {
    let mut ctx = crate::test_util::context();
    let (ds1, ds2) = (0x9400_0020, 0x9400_0021);
    {
        let mut st = lock();
        st.in_scene = false;
        st.objects.insert(
            ds1,
            surface(
                32,
                32,
                format::fmt::D24S8,
                D3DUSAGE_DEPTHSTENCIL,
                D3DPOOL_DEFAULT,
                0,
            ),
        );
        st.objects.insert(
            ds2,
            surface(
                32,
                32,
                format::fmt::D16,
                D3DUSAGE_DEPTHSTENCIL,
                D3DPOOL_DEFAULT,
                0,
            ),
        );
    }
    assert_eq!(
        IDirect3DDevice9::StretchRect(&mut ctx, 0, ds1, 0, ds2, 0, 0),
        D3DERR_INVALIDCALL
    );
    let mut st = lock();
    st.objects.remove(&ds1);
    st.objects.remove(&ds2);
}
