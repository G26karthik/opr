// Every pass draws one triangle that covers its viewport; uv runs from 0 to 1 across the viewport.
Texture2D<float4> src : register(t0);
SamplerState bilinear : register(s0);

struct Vertex {
    float4 pos : SV_Position;
    float2 uv : TEXCOORD0;
};

Vertex vs(uint id : SV_VertexID) {
    float2 p = float2((id << 1) & 2, id & 2);
    Vertex v;
    v.pos = float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
    v.uv = p;
    return v;
}

// Scales the whole of src to the viewport. Beyond 1.5 source pixels per output pixel a single
// bilinear tap skips pixels and thin text breaks up, so several taps average the area instead.
float4 scale(Vertex v) : SV_Target {
    float2 size;
    src.GetDimensions(size.x, size.y);
    float2 step = abs(float2(ddx(v.uv.x), ddy(v.uv.y)));
    float2 foot = step * size;
    int nx = foot.x > 1.5 ? (int)min(ceil(foot.x), 8) : 1;
    int ny = foot.y > 1.5 ? (int)min(ceil(foot.y), 8) : 1;
    float3 sum = 0;
    for (int y = 0; y < ny; y++)
        for (int x = 0; x < nx; x++)
            sum += src.SampleLevel(bilinear, v.uv + ((float2(x, y) + 0.5) / float2(nx, ny) - 0.5) * step, 0).rgb;
    return float4(sum / (nx * ny), 1);
}

// Premultiplied pixels, one to one.
float4 sprite(Vertex v) : SV_Target {
    float2 size;
    src.GetDimensions(size.x, size.y);
    return src.Load(int3(v.uv * size, 0));
}

// BT.709, limited range, from gamma-encoded RGB.
float3 yuv(float3 c) {
    float y = dot(c, float3(0.2126, 0.7152, 0.0722));
    return float3(16.0 / 255 + 219.0 / 255 * y, 128.0 / 255 + 224.0 / 255 * (c.b - y) / 1.8556,
                  128.0 / 255 + 224.0 / 255 * (c.r - y) / 1.5748);
}

float luma(Vertex v) : SV_Target {
    return yuv(src.Load(int3(v.pos.xy, 0)).rgb).x;
}

// One chroma sample per 2x2 pixels, sited like H.264 without chroma_loc_info says (type 0): on the even
// column, halfway between its two rows. The columns either side weigh half as much; left of the picture
// repeats the first column. soft/blend.rs and color.rs compute the same.
float2 chroma(Vertex v) : SV_Target {
    int3 p = int3(int2(v.pos.xy) * 2, 0);
    int3 left = int3(max(p.x - 1, 0), p.y, 0);
    int3 down = int3(0, 1, 0);
    float3 c = src.Load(left).rgb + src.Load(left + down).rgb + 2 * (src.Load(p).rgb + src.Load(p + down).rgb) +
               src.Load(p + int3(1, 0, 0)).rgb + src.Load(p + int3(1, 1, 0)).rgb;
    return yuv(c * 0.125).yz;
}
