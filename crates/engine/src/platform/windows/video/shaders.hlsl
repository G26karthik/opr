// Every pass draws one triangle that covers its viewport; uv runs from 0 to 1 across the viewport.
Texture2D<float4> src : register(t0);
SamplerState bilinear : register(s0);

// The part of src that a pass reads: the picture starts at origin, ends at pixel last and is size big.
// The screen is a WGC pool surface read in place, which may be larger than the picture.
cbuffer window : register(b0) {
    int2 origin;
    int2 last;
    int2 size;
};

float4 load(int2 p) {
    return src.Load(int3(clamp(p + origin, origin, last), 0));
}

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
    float2 dim;
    src.GetDimensions(dim.x, dim.y);
    float2 step = abs(float2(ddx(v.uv.x), ddy(v.uv.y)));
    float2 foot = step * size;
    int nx = foot.x > 1.5 ? (int)min(ceil(foot.x), 8) : 1;
    int ny = foot.y > 1.5 ? (int)min(ceil(foot.y), 8) : 1;
    float3 sum = 0;
    for (int y = 0; y < ny; y++)
        for (int x = 0; x < nx; x++)
        {
            float2 at = origin + (v.uv + ((float2(x, y) + 0.5) / float2(nx, ny) - 0.5) * step) * size;
            sum += src.SampleLevel(bilinear, clamp(at, origin + 0.5, last + 0.5) / dim, 0).rgb;
        }
    return float4(sum / (nx * ny), 1);
}

// Premultiplied pixels, one to one.
float4 sprite(Vertex v) : SV_Target {
    return load(int2(v.uv * size));
}

// A layer's pixel at picture position p, nothing outside the layer: origin is minus the layer's place.
float4 at(int2 p) {
    int2 q = p + origin;
    return all(q >= 0 && q < size) ? src.Load(int3(q, 0)) : 0;
}

// BT.709, limited range, from gamma-encoded RGB.
float3 yuv(float3 c) {
    float y = dot(c, float3(0.2126, 0.7152, 0.0722));
    return float3(16.0 / 255 + 219.0 / 255 * y, 128.0 / 255 + 224.0 / 255 * (c.b - y) / 1.8556,
                  128.0 / 255 + 224.0 / 255 * (c.r - y) / 1.5748);
}

float luma(Vertex v) : SV_Target {
    return yuv(load(int2(v.pos.xy)).rgb).x;
}

// One chroma sample per 2x2 pixels, sited like H.264 without chroma_loc_info says (type 0): on the even
// column, halfway between its two rows. The columns either side weigh half as much; left of the picture
// repeats the first column. soft/blend.rs and color.rs compute the same.
float2 chroma(Vertex v) : SV_Target {
    int2 p = int2(v.pos.xy) * 2;
    int2 left = int2(max(p.x - 1, 0), p.y);
    int2 down = int2(0, 1);
    float3 c = load(left).rgb + load(left + down).rgb + 2 * (load(p).rgb + load(p + down).rgb) +
               load(p + int2(1, 0)).rgb + load(p + int2(1, 1)).rgb;
    return yuv(c * 0.125).yz;
}

// A premultiplied layer blended straight into a plane that holds the screen: the blend keeps 1 - alpha
// of the plane, black level included, so the layer adds its own value less that share of black.
float4 sprite_luma(Vertex v) : SV_Target {
    float4 c = at(int2(v.pos.xy));
    return float4(yuv(c.rgb).x - (1 - c.a) * 16.0 / 255, 0, 0, c.a);
}

// The taps of chroma. Blending the planes rather than the pixels differs only where alpha changes
// between the taps, by how alpha and the screen vary together there.
float4 sprite_chroma(Vertex v) : SV_Target {
    int2 p = int2(v.pos.xy) * 2;
    int2 left = int2(max(p.x - 1, 0), p.y);
    int2 down = int2(0, 1);
    float4 c = at(left) + at(left + down) + 2 * (at(p) + at(p + down)) + at(p + int2(1, 0)) + at(p + int2(1, 1));
    c *= 0.125;
    return float4(yuv(c.rgb).yz - (1 - c.a) * 128.0 / 255, 0, c.a);
}
