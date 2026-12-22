// The edge of the play area: walls that appear when somebody comes close,
// a line on the floor, and markers for the middle and the front of the play
// area.  Everything is in the tracking space and in metres.

static const uint MOST_DEVICES = 8;

cbuffer Boundary : register(b1) {
    float4 wall_color;       // w: opacity
    float4 floor_color;      // the line on the floor and the markers
    float4 post_color;
    // Height of the floor, height of the walls, style (0 grid, 1 posts,
    // 2 none, 3 squares, 4 plain), 1 when the line on the floor always shows.
    float4 form;
    // Size of a grid cell, distance between posts, width of the lines on
    // the walls, width of the line on the floor.
    float4 sizes;
    // x: the line on the floor (0 solid, 1 dashes, 2 dots); y: what is drawn
    // (0 walls, 1 the line on the floor, 2 markers, 3 the play area); z: how
    // strongly the walls show everywhere.
    float4 mode;
    // Markers and the play area: their middle (x, z) and the cosine and sine
    // of their heading.
    float4 origin;
    // Half the width and depth of the play area.
    float4 half_area;
    // Headset and controllers: x, z, how close to the edge (0..1), and how
    // far along the wall they make it appear.
    float4 devices[MOST_DEVICES];
};

struct Wall {
    float4 position : SV_Position;
    float3 at : TEXCOORD0;
    // Metres along the edge and its length, metres across the line.
    float3 along : TEXCOORD1;
};

// One vertex per corner of a rectangle.  Walls: where it is on the floor,
// how far along the edge, and (x) the height as a part of the wall's.
// Lines: a point of the edge, how far along it, (x) the direction of the
// line's side as an angle and (y) which side, twice as large at the end of
// the edge.  The length is that of the whole wall, which may have several
// edges.  The play area: a corner of a
// square of 2 m, the direction of the line's side, and which side.
struct Corner {
    float2 at : POSITION;
    float2 along : TEXCOORD0;
    float2 side : TEXCOORD1;
};

// Half the width of the strip a line is drawn on: wide enough for its
// smoothed edges.
float strip(float width) {
    return width * 0.5 + max(0.01, width * 0.5);
}

float2 placed(float2 p) {
    // Turned like the play area: yaw a maps (x, z) to (x cos a + z sin a,
    // -x sin a + z cos a).
    return origin.xy + float2(p.x * origin.z + p.y * origin.w, -p.x * origin.w + p.y * origin.z);
}

Wall boundary_vs(Corner input) {
    Wall output;
    float y = form.x;
    float2 at = input.at;
    float3 along = float3(input.along, 0.0);
    if (mode.y < 0.5) {
        y += input.side.x * form.y;
    } else if (mode.y < 2.5) {
        float half_width = strip(sizes.w);
        float2 aside = float2(cos(input.side.x), sin(input.side.x));
        float2 ahead = float2(aside.y, -aside.x);
        // As far beyond the corner as the line is wide there, or it would
        // have a notch.
        float more = sizes.w * 0.5 * (abs(input.side.y) < 1.5 ? -1.0 : 1.0);
        float across = sign(input.side.y) * half_width;
        at += ahead * more + aside * across;
        along = float3(input.along.x + more, input.along.y, across);
        if (mode.y > 1.5) {
            at = placed(at);
        }
    } else {
        float half_width = strip(sizes.w);
        float2 aside = float2(cos(input.side.x), sin(input.side.x));
        float2 corner = input.at * half_area.xy;
        // The edge runs across its side's direction, from one corner to the
        // other.
        bool runs_along_z = abs(aside.x) > 0.5;
        float length_of_edge = 2.0 * (runs_along_z ? half_area.y : half_area.x);
        float start = runs_along_z ? corner.y + half_area.y : corner.x + half_area.x;
        float2 outward = runs_along_z ? float2(0.0, sign(input.at.y)) : float2(sign(input.at.x), 0.0);
        float more = sizes.w * 0.5;
        at = placed(corner + outward * more + aside * input.side.y * half_width);
        along = float3(start + more * sign(start - length_of_edge * 0.5), length_of_edge, input.side.y * half_width);
    }
    output.at = float3(at.x, y, at.y);
    output.position = mul(clip_from_room, float4(output.at, 1.0));
    output.along = along;
    return output;
}

// How strongly the wall shows at a point.
float strength(float2 p) {
    float most = mode.z;
    for (uint i = 0; i < MOST_DEVICES; i++) {
        float from = length(p - devices[i].xy);
        most = max(most, devices[i].z * (1.0 - smoothstep(devices[i].w * 0.35, devices[i].w, from)));
    }
    return most;
}

// How much of a line of `width` covers a pixel `from` its middle.  Lines
// thinner than a pixel fade instead of breaking up.
float seen(float from, float width, float pixel) {
    return saturate((width * 0.5 - from) / pixel + 0.5) * min(width / pixel, 1.0);
}

// Distance from the nearest line of a grid whose cells fit the length
// exactly.
float to_line(float p, float length_of, float cell) {
    float fitted = length_of / max(round(length_of / cell), 1.0);
    return abs(frac(p / fitted + 0.5) - 0.5) * fitted;
}

float4 wall_ps(Wall input) : SV_Target {
    float close = strength(input.at.xz);
    float2 p = float2(input.along.x, input.at.y - form.x);
    float2 pixel = max(float2(length(float2(ddx(p.x), ddy(p.x))), length(float2(ddx(p.y), ddy(p.y)))), 1e-5);
    float length_of_edge = input.along.y;
    float width = sizes.z;
    // The wall's colour, and the posts' over it.
    float lines = 0.0;
    float posts = 0.0;
    if (form.z < 0.5) {
        float2 from = float2(to_line(p.x, length_of_edge, sizes.x), to_line(p.y, form.y, sizes.x));
        lines = max(seen(from.x, width, pixel.x), seen(from.y, width, pixel.y));
        // Its surface, so that it is seen as a wall.
        lines = max(lines, 0.10);
    } else if (form.z < 1.5) {
        posts = seen(to_line(p.x, length_of_edge, sizes.y), width * 1.8, pixel.x);
        lines = seen(form.y - p.y, width * 2.4, pixel.y);
    } else if (form.z > 2.5 && form.z < 3.5) {
        // Squares: the inside of every cell, with a gap around it.
        float2 from = float2(to_line(p.x, length_of_edge, sizes.x), to_line(p.y, form.y, sizes.x));
        float gap = max(width * 2.0, sizes.x * 0.15);
        float2 inside = saturate((from - gap * 0.5) / pixel + 0.5);
        lines = inside.x * inside.y * 0.45;
    } else if (form.z > 3.5) {
        lines = max(0.30, seen(form.y - p.y, width * 2.4, pixel.y));
    }
    float wall = lines * close * wall_color.w;
    float post = posts * close * post_color.w;
    float a = post + wall * (1.0 - post);
    return float4(post_color.rgb * post + wall_color.rgb * wall * (1.0 - post), a);
}

// How much of a dashed or dotted line covers a pixel.
float pattern(float along_line, float length_of_line, float across, float width, float2 pixel) {
    if (mode.x < 0.5) {
        return seen(abs(across), width, pixel.y);
    }
    // Dashes four widths long with two widths between them, or dots one
    // width wide every two and a half; fitted to the edge.
    float period = mode.x < 1.5 ? width * 6.0 : width * 2.5;
    float fitted = length_of_line / max(round(length_of_line / period), 1.0);
    float from = abs(frac(along_line / fitted) - 0.5) * fitted;
    if (mode.x < 1.5) {
        return seen(abs(across), width, pixel.y) * seen(from, fitted * 4.0 / 6.0, pixel.x);
    }
    return seen(length(float2(from, across)), width, max(pixel.x, pixel.y));
}

float4 line_ps(Wall input) : SV_Target {
    float2 pixel = max(float2(length(float2(ddx(input.along.x), ddy(input.along.x))),
                              length(float2(ddx(input.along.z), ddy(input.along.z)))), 1e-5);
    // Markers and the play area always show; the line on the floor shows
    // with the walls or always.
    float shown = mode.y > 1.5 ? 1.0 : max(form.w, strength(input.at.xz));
    float a = pattern(input.along.x, input.along.y, input.along.z, sizes.w, pixel) * shown * floor_color.w;
    return float4(floor_color.rgb * a, a);
}
