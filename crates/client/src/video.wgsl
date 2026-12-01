struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    var positions = array<vec2<f32>, 3>(vec2(-1., 1.), vec2(3., 1.), vec2(-1., -3.));
    let pos = positions[index];
    return Vertex(vec4(pos, 0., 1.), (pos * vec2(1., -1.) + vec2(1.)) * 0.5);
}

@group(0) @binding(0) var pixels: texture_2d<f32>;
@group(0) @binding(1) var interpolator: sampler;

@fragment fn fragment(input: Vertex) -> @location(0) vec4<f32> {
    return vec4(textureSample(pixels, interpolator, input.uv).rgb, 1.);
}
