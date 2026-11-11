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

@fragment
fn fragment(
    vertex_output: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    let weights = vertex_output.color;
    let uv = vertex_output.uv;
    let surface = textureSample(sand_texture, sand_sampler, uv) * weights.r
        + textureSample(dirt_texture, dirt_sampler, uv) * weights.g
        + textureSample(grass_texture, grass_sampler, uv) * weights.b
        + textureSample(rock_texture, rock_sampler, uv) * weights.a;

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
