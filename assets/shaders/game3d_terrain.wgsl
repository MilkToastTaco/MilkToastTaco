#import bevy_pbr::{
    forward_io::{FragmentOutput, VertexOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
    pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT,
}

@group(#{MATERIAL_BIND_GROUP}) @binding(100) var sand_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(101) var sand_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(102) var dirt_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(103) var dirt_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(104) var grass_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(105) var grass_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(106) var rock_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(107) var rock_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(108) var snow_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(109) var snow_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(110) var cold_grass_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(111) var cold_grass_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(112) var forest_grass_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(113) var forest_grass_sampler: sampler;

@fragment
fn fragment(
    vertex_output: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    let weights = vertex_output.color;
    let uv = vertex_output.uv;
    let climate = vertex_output.uv_b;
    let uv_dx = dpdx(uv);
    let uv_dy = dpdy(uv);
    var surface = vec4<f32>(0.0);
    if weights.r > 0.0 {
        surface += textureSampleGrad(sand_texture, sand_sampler, uv, uv_dx, uv_dy) * weights.r;
    }
    if weights.g > 0.0 {
        surface += textureSampleGrad(dirt_texture, dirt_sampler, uv, uv_dx, uv_dy) * weights.g;
    }
    if weights.b > 0.0 {
        let cold = 1.0 - smoothstep(0.35, 0.68, climate.x);
        let forest = smoothstep(0.28, 0.65, climate.y) * smoothstep(0.2, 0.62, climate.x);
        let plains = max(1.0 - cold - forest, 0.0);
        let vegetation_total = max(cold + forest + plains, 0.0001);
        let cold_sample =
            textureSampleGrad(cold_grass_texture, cold_grass_sampler, uv, uv_dx, uv_dy);
        let forest_sample =
            textureSampleGrad(forest_grass_texture, forest_grass_sampler, uv, uv_dx, uv_dy);
        let plains_sample = textureSampleGrad(grass_texture, grass_sampler, uv, uv_dx, uv_dy);
        surface += (cold_sample * cold + forest_sample * forest + plains_sample * plains)
            / vegetation_total
            * weights.b;
    }
    if weights.a > 0.0 {
        let temperature = climate.x;
        let snow = 1.0 - smoothstep(0.25, 0.58, temperature);
        let rock_sample = textureSampleGrad(rock_texture, rock_sampler, uv, uv_dx, uv_dy);
        let snow_sample = textureSampleGrad(snow_texture, snow_sampler, uv, uv_dx, uv_dy);
        surface += mix(rock_sample, snow_sample, snow) * weights.a;
    }

    var pbr_input = pbr_input_from_standard_material(vertex_output, is_front);
    pbr_input.material.base_color = surface;

    var output: FragmentOutput;
    if ((pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u) {
        output.color = apply_pbr_lighting(pbr_input);
    } else {
        output.color = pbr_input.material.base_color;
    }
    output.color = main_pass_post_lighting_processing(pbr_input, output.color);
    return output;
}
