struct PresentUniforms {
    display_id: u32,
    palette_shift: u32,
    apply_srgb: u32,
    _pad0: u32,
};

@group(0) @binding(0) var sim_tex: texture_2d<f32>;
@group(0) @binding(1) var sim_sampler: sampler;
@group(0) @binding(2) var palette_lut: texture_2d<f32>;
@group(0) @binding(3) var<uniform> pu: PresentUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    // Branchless bit-trick full-screen triangle covering NDC [-1, 1] x [-1, 1] with top-left UV (0, 0).
    let x = f32((idx & 1u) << 2u) - 1.0;
    let y = 1.0 - f32((idx & 2u) << 1u);
    var out: VsOut;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

fn srgb_from_linear(c: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let cutoff = clamped <= vec3<f32>(0.0031308);
    let lower = clamped * 12.92;
    let higher = 1.055 * pow(clamped, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(higher, lower, cutoff);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let d = uv - 0.5;
    var q = uv;

    // All 9 DisplayTransform modes fold symmetrically around image center (0.5, 0.5).
    switch (pu.display_id) {
        case 1u: { q = uv; }
        case 2u: { q = vec2<f32>(uv.x, 1.0 - uv.y); }
        case 3u: { q = vec2<f32>(0.5 + abs(d.x), uv.y); }
        case 4u: { q = vec2<f32>(0.5 - abs(d.x), uv.y); }
        case 5u: { q = vec2<f32>(0.5 + abs(d.x), 0.5 - abs(d.y)); }
        case 6u: { q = vec2<f32>(0.5 + d.y, 0.5 + abs(d.x)); }
        case 7u: { q = vec2<f32>(0.5 - d.y, 0.5 - abs(d.x)); }
        case 8u: {
            let ad = abs(d);
            let folded = select(vec2<f32>(ad.y, ad.x), vec2<f32>(ad.x, ad.y), ad.x > ad.y);
            q = vec2<f32>(0.5 + folded.x, 0.5 - folded.y);
        }
        case 9u: { q = vec2<f32>(uv.x, 0.5 - abs(d.y)); }
        default: { q = uv; }
    }

    let intensity = clamp(
        textureSample(sim_tex, sim_sampler, clamp(q, vec2<f32>(0.0), vec2<f32>(1.0))).r,
        0.0,
        1.0
    );
    var palette_index = min(255u, u32(round(intensity * 255.0)));

    if (pu.palette_shift != 0u && palette_index > 0u) {
        let shifted = (palette_index - 1u) + pu.palette_shift;
        palette_index = 1u + select(shifted, shifted - 255u, shifted >= 255u);
    }

    // `palette_lut` is an Rgba8UnormSrgb 256x1 texture baked with gamma on CPU;
    // textureLoad returns hardware-decoded linear RGB with zero pow() instructions.
    let rgb = textureLoad(palette_lut, vec2<i32>(i32(palette_index), 0), 0).rgb;
    if (pu.apply_srgb != 0u) {
        return vec4<f32>(srgb_from_linear(rgb), 1.0);
    }
    return vec4<f32>(rgb, 1.0);
}

// Separate viewport-clipped HUD overlay pass (runs ONLY over the HUD rectangle with hardware alpha blend).
@group(0) @binding(0) var hud_tex: texture_2d<f32>;
@group(0) @binding(1) var hud_sampler: sampler;

@fragment
fn hud_fs(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(hud_tex, hud_sampler, in.uv);
}
