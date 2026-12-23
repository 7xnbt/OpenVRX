// The edge of the play area: walls that appear when somebody comes close,
// a line on the floor with a soft light beside it, and markers for the
// middle and the front of the play area.  Everything is in the tracking
// space and in metres.
//
// The settings pages show the boundary with the same formulas, which are in
// openvrx-config/src/boundary/pattern.rs.  A test compares both.

static const uint MOST_DEVICES = 8;

// `struct Constants` of paint/boundary.rs; a test compares the layouts.
cbuffer Boundary : register(b1) {
    float4 wall_color;       // w: opacity
    float4 floor_color;      // the line on the floor and the markers
    float4 post_color;
    // Colour of what somebody touches; w: how much of it everything has.
    float4 warning;
    // Height of the floor, height of the walls, style, 1 when the line on
    // the floor always shows.
    float4 form;
    // Size of a cell, distance between posts, width of the lines on the
    // walls, width of the line on the floor.
    float4 sizes;
    // How much is filled between the lines, the part of the height over
    // which the walls fade, 1 with a line along the top, softness.
    float4 finish;
    // x: the line on the floor (0 solid, 1 dashes, 2 dots); y: what is drawn
    // (0 walls, 1 the line on the floor, 2 markers, 3 the play area, 4 the
    // floor beside the line); z: how strongly the walls show everywhere; w:
    // how many cells the pattern has moved.
    float4 mode;
    // Markers and the play area: their middle (x, z) and the cosine and sine
    // of their heading.
    float4 origin;
    // Half the width and depth of the play area; the light beside the line
    // on the floor, and how much of the floor outside is filled.
    float4 ground;
    // How many devices there are; 1 with a cross in the middle; 1 with an
    // arrow to the front.
    float4 marks;
    // Headset and controllers: x, z, how close to the edge (0..1), and how
    // far along the wall they make it appear.
    float4 devices[MOST_DEVICES];
    // The same ones: height, how much of the warning colour the edge has at
    // them (0..1), how far around them that reaches, and how far they are
    // from the edge themselves.
    float4 touches[MOST_DEVICES];
};

static const float GRID = 0.0;
static const float POSTS = 1.0;
static const float SQUARES = 3.0;
static const float PLAIN = 4.0;
static const float DOTS = 5.0;
static const float HEXAGONS = 6.0;
static const float LINES = 7.0;
static const float DIAGONAL = 8.0;

// How much of what is behind them a plain wall and the inside of a square
// cover.
static const float PLAIN_COVER = 0.30;
static const float SQUARE_COVER = 0.45;
// The space between two squares as a part of a cell at most.  The settings
// stay below it; cells that were made to fit a short wall may not.
static const float WIDEST_GAP = 0.6;
// The same of a line or a dot, so that something stays open beside it.
static const float WIDEST_LINE = 0.7;
// Opacity that a part in the warning colour has at least, and how much the
// wall is filled where it is touched.
static const float WARNED_OPACITY = 0.85;
static const float TOUCHED_FILL = 0.35;
// How far the light of the line reaches into the room, and how far the floor
// outside is filled.
static const float GLOW_WIDTH = 0.35;
static const float OUTSIDE_WIDTH = 1.5;
// The cross in the middle: the length of its arms.  The arrow to the front:
// where its shaft begins and ends, and how far its head reaches back and to
// the side.
static const float CROSS = 0.15;
static const float3 ARROW = float3(0.25, 0.65, 0.12);

struct Wall {
    float4 position : SV_Position;
    float3 at : TEXCOORD0;
    // Metres along the edge and its length, metres across the line.
    float3 along : TEXCOORD1;
};

// One vertex per corner of a rectangle, whose corners come in the order: one
// side at the start, the other side there, the same two at the end.
// Walls: where it is on the floor, how far along the edge, and (x) the
// height as a part of the wall's.
// Lines: a point of the edge, how far along it, (x) the direction of the
// line's side as an angle and (y) how far the corner is ahead for every
// metre to that side, so that lines meet without a gap or an overlap; 100
// for an end that meets nothing.  The length is that of the whole wall,
// which may have several edges.
// The play area: a corner of a square of 2 m and the direction of the line's
// side.  Markers: a point of a square around them.
// The floor: a point of it, and (x of `along`) its distance from the edge.
struct Corner {
    float2 at : POSITION;
    float2 along : TEXCOORD0;
    float2 side : TEXCOORD1;
    uint number : SV_VertexID;
};

// Size of a pixel at a point, about: more on a floor that is seen at a flat
// angle.
float pixel_at(float3 p, bool on_floor) {
    float3 eye = float3(room_from_eye._m03, room_from_eye._m13, room_from_eye._m23);
    float far = distance(eye, p);
    float flat = on_floor ? max(far / max(abs(eye.y - p.y), 0.1), 1.0) : 1.0;
    return far * (fov.y - fov.x) * extent.z * flat;
}

// Half the width of the strip a line is drawn on: wide enough for its
// smoothed edges.
float strip(float width, float3 p) {
    return width * 0.5 + clamp(pixel_at(p, true) * 1.5, 0.005, 0.5);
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
    // Which side of the line, and which end of it.
    float to_side = (input.number & 1) ? 1.0 : -1.0;
    float to_end = (input.number & 2) ? 1.0 : -1.0;
    float2 aside = float2(cos(input.side.x), sin(input.side.x));
    if (mode.y < 0.5) {
        y += input.side.x * form.y;
        if (input.side.x > 0.5) {
            // Room for the smoothed upper edge.
            y += 3.0 * pixel_at(float3(at.x, y, at.y), false);
        }
    } else if (mode.y < 1.5) {
        float2 ahead = float2(aside.y, -aside.x);
        float across = to_side * strip(sizes.w, float3(at.x, y, at.y));
        // An end that meets nothing goes as far as the line is wide, or a
        // corner would have a notch there.
        float more = input.side.y > 99.0 ? sizes.w * 0.5 * to_end : input.side.y * across;
        at += ahead * more + aside * across;
        along = float3(input.along.x + more, input.along.y, across);
    } else if (mode.y < 2.5) {
        along = float3(at, 0.0);
        at = placed(at);
    } else if (mode.y < 3.5) {
        float2 corner = input.at * ground.xy;
        // The edge runs across its side's direction, from one corner to the
        // other.
        bool runs_along_z = abs(aside.x) > 0.5;
        float length_of_edge = 2.0 * (runs_along_z ? ground.y : ground.x);
        float start = runs_along_z ? corner.y + ground.y : corner.x + ground.x;
        float2 outward = runs_along_z ? float2(0.0, sign(input.at.y)) : float2(sign(input.at.x), 0.0);
        float2 middle = placed(corner);
        float half_width = strip(sizes.w, float3(middle.x, y, middle.y));
        float more = sizes.w * 0.5;
        at = placed(corner + outward * more + aside * to_side * half_width);
        along = float3(start + more * sign(start - length_of_edge * 0.5), length_of_edge, to_side * half_width);
    }
    output.at = float3(at.x, y, at.y);
    output.position = mul(clip_from_room, float4(output.at, 1.0));
    output.along = along;
    return output;
}

// How strongly the wall shows at a point.  It fades over the part of a
// device's reach that is beyond its own distance, so that the point nearest
// to it is as strong as the device makes it.
float strength(float2 p) {
    float most = mode.z;
    for (uint i = 0; i < (uint)marks.x; i++) {
        float reach = devices[i].w;
        float inner = min(lerp(reach, touches[i].w, finish.w), reach - 0.02);
        most = max(most, devices[i].z * (1.0 - smoothstep(inner, reach, distance(p, devices[i].xy))));
    }
    return most;
}

// How much of the warning colour a point has.  On the floor the height of a
// device doesn't matter.
float heat(float3 p, bool on_floor) {
    float most = 0.0;
    for (uint i = 0; i < (uint)marks.x; i++) {
        float3 from = p - float3(devices[i].x, on_floor ? p.y : touches[i].x, devices[i].y);
        most = max(most, touches[i].y * (1.0 - smoothstep(0.0, max(touches[i].z, 0.01), length(from))));
    }
    return most;
}

// The opacity of a part that has so much of the warning colour.
float strong(float opacity, float hot) {
    return lerp(opacity, max(opacity, WARNED_OPACITY), hot);
}

// How a point on a surface moves with the pixel to the right, and with the
// one below.
struct Pixel {
    float2 right;
    float2 down;
};

float size_along(Pixel pixel, float2 direction) {
    return max(length(float2(dot(direction, pixel.right), dot(direction, pixel.down))), 1e-5);
}

// How much of a line covers a pixel `from` its middle.  A line thinner than
// a pixel is drawn one pixel wide and as much weaker, so that it neither
// breaks up nor flickers while the head moves.
float covered(float from, float width, float pixel) {
    float drawn = max(width, pixel);
    return saturate((drawn * 0.5 - from) / pixel + 0.5) * width / drawn;
}

// Where a pixel sees more than a cell of a pattern, only its average.
float averaged(float seen, float average, float pixel) {
    return lerp(seen, min(average, 1.0), saturate(pixel * 2.0 - 1.0));
}

// Lines at every whole number.
float lines_at(float p, float width, float pixel) {
    width = min(width, WIDEST_LINE);
    return averaged(covered(abs(frac(p + 0.5) - 0.5), width, pixel), width, pixel);
}

// The middle of the nearest cell to a point, when the cells of every second
// row lie between those of the row before; as seen from there.
float2 staggered(float2 p, float2 size) {
    float2 even = (frac(p / size) - 0.5) * size;
    float2 odd = (frac(p / size + 0.5) - 0.5) * size;
    return dot(even, even) < dot(odd, odd) ? even : odd;
}

// The edges of hexagons that are one wide.
float hexagons(float2 p, float width, Pixel pixel) {
    width = min(width, WIDEST_LINE);
    float2 from = staggered(p, float2(1.0, 1.7320508));
    float2 q = abs(from);
    float slanted = q.x * 0.5 + q.y * 0.8660254;
    float2 side = q.x > slanted ? float2(1.0, 0.0) : float2(from.x < 0.0 ? -0.5 : 0.5, from.y < 0.0 ? -0.8660254 : 0.8660254);
    float size = size_along(pixel, side);
    return averaged(covered(0.5 - max(q.x, slanted), width, size), width * (2.0 - width), size);
}

// Round dots, one per cell and one between every four.
float dots(float2 p, float width, Pixel pixel) {
    width = min(width, WIDEST_LINE);
    float2 from = staggered(p, 1.0);
    float away = max(length(from), 1e-4);
    float size = size_along(pixel, from / away);
    float drawn = max(width, size);
    float seen = saturate((drawn * 0.5 - away) / size + 0.5) * (width / drawn) * (width / drawn);
    return averaged(seen, width * width * 1.5707963, size);
}

// Squares with round corners and gaps between them, whose width is a part of a
// cell's width and height.  Like a thin line, a gap thinner than a pixel is
// drawn one pixel wide and as much weaker.
float squares(float2 p, float2 gap, Pixel pixel) {
    const float around = 0.08;
    gap = min(gap, WIDEST_GAP);
    float2 from = frac(p) - 0.5;
    float2 q = abs(from) - (0.5 - gap * 0.5) + around;
    float2 beyond = max(q, 0.0);
    float away = length(beyond) + min(max(q.x, q.y), 0.0) - around;
    float2 side = beyond.x > 0.0 && beyond.y > 0.0 ? beyond / max(length(beyond), 1e-6) : (q.x > q.y ? float2(1.0, 0.0) : float2(0.0, 1.0));
    float size = size_along(pixel, side * float2(from.x < 0.0 ? -1.0 : 1.0, from.y < 0.0 ? -1.0 : 1.0));
    float width = dot(gap, side * side);
    float drawn = max(width, size);
    float open = saturate((away + (drawn - width) * 0.5) / size + 0.5) * width / drawn;
    return averaged(1.0 - open, (1.0 - gap.x) * (1.0 - gap.y), size);
}

// Cells per metre, so that whole ones fit a length.
float fitting(float length_of, float cell) {
    return max(round(length_of / cell), 1.0) / length_of;
}

float4 wall_ps(Wall input) : SV_Target {
    Pixel pixel;
    float2 p = float2(input.along.x, input.at.y - form.x);
    pixel.right = ddx(p);
    pixel.down = ddy(p);
    float close = strength(input.at.xz);
    // Most of the walls is far from everybody.
    [branch] if (close < 0.001) {
        return 0.0;
    }
    float length_of_edge = input.along.y;
    float height = form.y;
    float width = sizes.z;
    float moved = mode.w;
    float style = form.z;
    float across = fitting(length_of_edge, sizes.x);
    float up = fitting(height, sizes.x);
    float2 level = float2(size_along(pixel, float2(1.0, 0.0)), size_along(pixel, float2(0.0, 1.0)));
    // Cells that are as high as they are wide.
    float2 cells = p * across + float2(moved, 0.0);
    Pixel in_cells;
    in_cells.right = pixel.right * across;
    in_cells.down = pixel.down * across;

    float pattern = 0.0;
    float post = 0.0;
    [branch] if (style == GRID) {
        pattern = max(lines_at(cells.x, width * across, level.x * across), lines_at(p.y * up, width * up, level.y * up));
    } else if (style == POSTS) {
        float posts = fitting(length_of_edge, sizes.y);
        post = lines_at(p.x * posts + moved, width * 1.8 * posts, level.x * posts);
    } else if (style == SQUARES) {
        Pixel uneven;
        uneven.right = pixel.right * float2(across, up);
        uneven.down = pixel.down * float2(across, up);
        pattern = squares(float2(cells.x, p.y * up), width * 5.0 * float2(across, up), uneven) * SQUARE_COVER;
    } else if (style == PLAIN) {
        pattern = PLAIN_COVER;
    } else if (style == DOTS) {
        pattern = dots(cells, width * 3.0 * across, in_cells);
    } else if (style == HEXAGONS) {
        pattern = hexagons(cells, width * across, in_cells);
    } else if (style == LINES) {
        pattern = lines_at(p.y * up - moved, width * up, level.y * up);
    } else {
        pattern = lines_at(cells.x + cells.y, width * 2.8284271 * across, size_along(in_cells, 1.0));
    }
    float fade = finish.y > 0.0 ? smoothstep(0.0, 1.0, (1.0 - p.y / height) / finish.y) : 1.0;
    float edge = saturate((height - p.y) / level.y + 0.5);
    float cover = lerp(pattern, 1.0, finish.x) * fade;
    if (finish.z > 0.5) {
        float thick = width * 1.2;
        cover = max(cover, covered(abs(height - thick * 0.5 - p.y), thick, level.y));
    }

    // Around whoever touches it, it takes on the warning colour and is
    // filled.
    float touched = heat(input.at, false);
    float hot = max(touched, warning.w);
    float wall = cover * edge * strong(wall_color.w, hot);
    wall += touched * touched * TOUCHED_FILL * edge * (1.0 - wall);
    wall *= close;
    post *= fade * edge * strong(post_color.w, hot) * close;
    // The posts lie over the wall.
    float3 light = lerp(post_color.rgb, warning.rgb, hot) * post + lerp(wall_color.rgb, warning.rgb, hot) * wall * (1.0 - post);
    return float4(light, post + wall * (1.0 - post));
}

// How much of a dashed or dotted line covers a pixel.
float line_cover(float along_line, float length_of_line, float across, float width, float2 pixel) {
    float solid = covered(abs(across), width, pixel.y);
    if (mode.x < 0.5) {
        return solid;
    }
    // Dashes four widths long with two widths between them, or dots one
    // width wide every two and a half; fitted to the edge.
    float period = mode.x < 1.5 ? width * 6.0 : width * 2.5;
    float fitted = length_of_line / max(round(length_of_line / period), 1.0);
    float from = abs(frac(along_line / fitted) - 0.5) * fitted;
    float of_cell = pixel.x / fitted;
    if (mode.x < 1.5) {
        return solid * averaged(covered(from, fitted * 4.0 / 6.0, pixel.x), 4.0 / 6.0, of_cell);
    }
    return lerp(covered(length(float2(from, across)), width, max(pixel.x, pixel.y)), solid * 0.31, saturate(of_cell * 2.0 - 1.0));
}

// Distance of a point from the line between two others.
float from_line(float2 p, float2 a, float2 b) {
    float2 ahead = b - a;
    return distance(p, a + ahead * saturate(dot(p - a, ahead) / dot(ahead, ahead)));
}

// The cross and the arrow in one, so that nothing is drawn twice where their
// lines meet.
float marker(float2 p, float width) {
    float from = 1e3;
    if (marks.y > 0.5) {
        from = min(from_line(p, float2(-CROSS, 0.0), float2(CROSS, 0.0)), from_line(p, float2(0.0, -CROSS), float2(0.0, CROSS)));
    }
    if (marks.z > 0.5) {
        // It is the same to both sides, and the front is at -z.
        float2 q = float2(abs(p.x), -p.y);
        from = min(from, min(from_line(q, float2(0.0, ARROW.x), float2(0.0, ARROW.y)), from_line(q, float2(0.0, ARROW.y), float2(ARROW.z, ARROW.y - ARROW.z))));
    }
    float pixel = max(length(float2(ddx(from), ddy(from))), 1e-5);
    return covered(from, width, pixel);
}

float4 line_ps(Wall input) : SV_Target {
    float2 pixel = max(float2(length(float2(ddx(input.along.x), ddy(input.along.x))),
                              length(float2(ddx(input.along.z), ddy(input.along.z)))), 1e-5);
    float cover;
    // Markers and the play area always show, in their own colour; the line on
    // the floor shows with the walls or always.
    float shown = 1.0;
    float hot = 0.0;
    if (mode.y > 1.5 && mode.y < 2.5) {
        cover = marker(input.along.xy, sizes.w);
    } else {
        cover = line_cover(input.along.x, input.along.y, input.along.z, sizes.w, pixel);
    }
    if (mode.y < 1.5) {
        shown = max(form.w, strength(input.at.xz));
        hot = max(heat(input.at, true), warning.w);
    }
    float a = cover * shown * strong(floor_color.w, hot);
    return float4(lerp(floor_color.rgb, warning.rgb, hot) * a, a);
}

// The light beside the line, inside the room, and the floor outside.
float4 floor_ps(Wall input) : SV_Target {
    float from_edge = input.along.x;
    float pixel = max(length(float2(ddx(from_edge), ddy(from_edge))), 1e-5);
    float close = strength(input.at.xz);
    float inside = 1.0 - saturate(from_edge / GLOW_WIDTH);
    float outside = 1.0 - smoothstep(0.0, OUTSIDE_WIDTH, -from_edge);
    float cover = lerp(ground.w * outside * close, ground.z * 0.5 * inside * inside * max(form.w, close), saturate(from_edge / pixel + 0.5));
    float hot = max(heat(input.at, true), warning.w);
    float a = cover * strong(floor_color.w, hot);
    return float4(lerp(floor_color.rgb, warning.rgb, hot) * a, a);
}
