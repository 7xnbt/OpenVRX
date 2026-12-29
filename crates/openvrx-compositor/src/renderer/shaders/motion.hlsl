// Motion smoothing: how what an eye saw moved from one frame of a program to
// the next, and where it will be a moment later.
//
// Everything is measured on small pictures of the brightness that cover the
// eye's whole view.  Places and movements are parts of that view, 0..1 from
// its upper left, whatever the size of an image.

// The program's image.
Texture2DArray<float4> picture : register(t0);
// What the steps before this one made.
Texture2D<float4> first : register(t1);
Texture2D<float4> second : register(t2);
SamplerState smooth_sampler : register(s0);

cbuffer Motion : register(b1) {
    // From directions in the new frame's view to those in the last one's.
    float4x4 turn;
    // Part of the program's image: u0, v0, u1, v1.
    float4 bounds;
    // Edges of the view as tangents: left, right, up, down.
    float4 edges;
    // Texels along a side of the target and of `first`; how far to search in
    // texels, 0 to go on from `second`; 1 for the last search.
    float4 sizes;
    // Part of the movement that is still to come; 1 when the program's image
    // is gamma-encoded and the view doesn't know.
    float4 amount;
};

// Texels to each side that are compared.
static const int AROUND = 2;
static const int COMPARED = (2 * AROUND + 1) * (2 * AROUND + 1);
// Differences in brightness that a movement must save per texel it is away
// from the one that was expected, and compared with none at all.
static const float PER_TEXEL = 0.0015;
static const float FOR_MOVING = 0.003;
// From one difference on a movement is doubtful, from the other it is wrong.
static const float DOUBTFUL = 0.05;
static const float WRONG = 0.11;
// Part of all differences that may be left after the movements.
static const float MUCH_LEFT = 0.35;
static const float TOO_MUCH_LEFT = 0.5;
// Places along each side that are looked at for that.
static const float LOOKED_AT = 40.0;

// Brightness about as the eye judges it, averaged over the texel.
float4 brightness_ps(Full input) : SV_Target {
    float sum = 0.0;
    [unroll] for (int y = 0; y < 4; y++) {
        [unroll] for (int x = 0; x < 4; x++) {
            float2 at = (input.position.xy + (float2(x, y) - 1.5) / 4.0) / sizes.x;
            float3 c = max(picture.SampleLevel(smooth_sampler, float3(lerp(bounds.xy, bounds.zw, at), 0.0), 0.0).rgb, 0.0);
            c = amount.y > 0.5 ? to_linear(c) : c;
            sum += dot(c, float3(0.2126, 0.7152, 0.0722));
        }
    }
    return float4(sqrt(min(sum / 16.0, 4.0)), 0.0, 0.0, 0.0);
}

// The new frame, and beside it the last one, turned to where the new one looks:
// what is left is what turning the picture can't make up for.
float4 pair_ps(Full input) : SV_Target {
    float2 at = input.position.xy / sizes.x;
    float now = first.SampleLevel(smooth_sampler, at, 0.0).r;
    float3 d = mul((float3x3)turn, float3(lerp(edges.x, edges.y, at.x), lerp(edges.z, edges.w, at.y), -1.0));
    float depth = max(-d.z, 1e-4);
    float2 was_at = float2(d.x / depth - edges.x, edges.z - d.y / depth) / float2(edges.y - edges.x, edges.z - edges.w);
    // What the last frame didn't show hasn't moved, as far as anybody knows.
    bool known = d.z < 0.0 && all(was_at >= 0.0) && all(was_at <= 1.0);
    float was = known ? second.SampleLevel(smooth_sampler, was_at, 0.0).r : now;
    return float4(now, was, 0.0, 0.0);
}

// Half the size.
float4 half_ps(Full input) : SV_Target {
    return first.SampleLevel(smooth_sampler, input.position.xy / sizes.x, 0.0);
}

// How different the surroundings of a place are from where they would have
// been in the last frame.
float difference(float2 at, float mine[COMPARED], float2 movement) {
    float sum = 0.0;
    [unroll] for (int i = 0; i < COMPARED; i++) {
        float2 beside = float2(i % (2 * AROUND + 1) - AROUND, i / (2 * AROUND + 1) - AROUND) / sizes.y;
        sum += abs(mine[i] - first.SampleLevel(smooth_sampler, at + beside - movement, 0.0).g);
    }
    return sum / COMPARED;
}

// From three differences next to each other, where the least one would be.
float between(float before, float here, float after) {
    float rise = max(before, after) - here;
    return rise > 1e-4 ? clamp(0.5 * (before - after) / rise, -0.5, 0.5) : 0.0;
}

// The movement that explains a place best.
float4 search_ps(Full input) : SV_Target {
    float2 at = input.position.xy / sizes.x;
    float texel = 1.0 / sizes.y;
    float mine[COMPARED];
    [unroll] for (int i = 0; i < COMPARED; i++) {
        float2 beside = float2(i % (2 * AROUND + 1) - AROUND, i / (2 * AROUND + 1) - AROUND) * texel;
        mine[i] = first.SampleLevel(smooth_sampler, at + beside, 0.0).r;
    }
    float still = difference(at, mine, 0.0);
    float2 expected = 0.0;
    float reach = sizes.z;
    if (reach < 0.5) {
        // What was found on the smaller picture, here or right beside it: the
        // edge of something that moves isn't exactly where it was there.
        reach = 1.0;
        float least = still;
        float2 apart = 2.0 / sizes.x;
        [loop] for (int n = 0; n < 5; n++) {
            float2 beside = n == 0 ? 0.0 : float2(n & 1 ? 1.0 : -1.0, n & 2 ? 1.0 : -1.0) * apart;
            float2 movement = second.SampleLevel(smooth_sampler, at + beside, 0.0).xy;
            float found = difference(at, mine, movement) + FOR_MOVING * 0.5;
            if (found < least) {
                least = found;
                expected = movement;
            }
        }
    }
    float2 best = 0.0;
    float least = still;
    [loop] for (float y = -reach; y <= reach; y += 1.0) {
        [loop] for (float x = -reach; x <= reach; x += 1.0) {
            float2 movement = expected + float2(x, y) * texel;
            float found = difference(at, mine, movement) + PER_TEXEL * length(float2(x, y)) + FOR_MOVING;
            if (found < least) {
                least = found;
                best = movement;
            }
        }
    }
    if (sizes.w > 0.5 && any(best != 0.0)) {
        float here = difference(at, mine, best);
        float2 across = float2(texel, 0.0), down = float2(0.0, texel);
        float left = difference(at, mine, best - across), right = difference(at, mine, best + across);
        float above = difference(at, mine, best - down), below = difference(at, mine, best + down);
        best += float2(between(left, here, right), between(above, here, below)) * texel;
        // Something that wasn't there before, or another place altogether.
        best *= 1.0 - smoothstep(DOUBTFUL, WRONG, here);
        least = here;
    }
    return float4(best, min(least, still), still);
}

// How far the movements can be trusted, one number for the whole view.  In
// another place, or after a jump, something similar is found for everything
// too, but it explains much less of the differences.
float4 trust_ps(Full input) : SV_Target {
    float left = 0.0, all = 0.0;
    [loop] for (float y = 0.5; y < LOOKED_AT; y += 1.0) {
        [loop] for (float x = 0.5; x < LOOKED_AT; x += 1.0) {
            float2 found = first.SampleLevel(smooth_sampler, float2(x, y) / LOOKED_AT, 0.0).zw;
            if (found.y > 0.02) {
                left += found.x;
                all += found.y;
            }
        }
    }
    float unexplained = all > 0.0 ? left / all : 0.0;
    return float4(1.0 - smoothstep(MUCH_LEFT, TOO_MUCH_LEFT, unexplained), unexplained, 0.0, 0.0);
}

// Of the nine movements around a place, the one the others agree with most.
float4 agreed_ps(Full input) : SV_Target {
    int2 at = int2(input.position.xy);
    int last = int(sizes.y) - 1;
    float2 around[9];
    [unroll] for (int i = 0; i < 9; i++) {
        around[i] = first.Load(int3(clamp(at + int2(i % 3 - 1, i / 3 - 1), 0, last), 0)).xy;
    }
    float2 best = around[4];
    float least = 1e9;
    [unroll] for (int a = 0; a < 9; a++) {
        float sum = 0.0;
        [unroll] for (int b = 0; b < 9; b++) {
            sum += length(around[a] - around[b]);
        }
        if (sum < least) {
            least = sum;
            best = around[a];
        }
    }
    return float4(best, 0.0, 0.0);
}

// A net over the frame whose knots move on.  What moves farther is in front,
// and where something leaves a gap the net stretches over it.

struct Knot {
    float4 position : SV_Position;
    float2 from : TEXCOORD0;
};

static const float CELLS = 128.0;  // `CELLS` of motion.rs

Knot moved_vs(uint id : SV_VertexID, uint row : SV_InstanceID) {
    float2 at = float2(id >> 1, row + (id & 1)) / CELLS;
    float2 movement = first.SampleLevel(smooth_sampler, at, 0.0).xy * amount.x * second.Load(int3(0, 0, 0)).x;
    // The net is fixed at the edges of the view.
    if (any(at <= 0.0) || any(at >= 1.0)) {
        movement = 0.0;
    }
    float2 to = at + movement;
    Knot output;
    output.position = float4(to.x * 2.0 - 1.0, 1.0 - to.y * 2.0, 1.0 - saturate(length(movement) * 4.0) * 0.99, 1.0);
    output.from = at;
    return output;
}

// How far beside a place the frame has what belongs there now.
float4 moved_ps(Knot input) : SV_Target {
    return float4(input.from - input.position.xy / sizes.x, 0.0, 0.0);
}
