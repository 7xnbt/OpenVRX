//! GLSL sources (GLSL 1.40 / OpenGL 3.1).  All lighting is done in linear
//! light and encoded to sRGB at the end, because egui paints into a
//! non-sRGB framebuffer.

/// Shared helpers prepended to every fragment shader.
pub const COMMON_FS: &str = r#"
vec3 to_srgb(vec3 c) {
    c = max(c, vec3(0.0));
    vec3 lo = c * 12.92;
    vec3 hi = 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055;
    return mix(lo, hi, step(vec3(0.0031308), c));
}
// Filmic-ish soft shoulder so bright sun highlights do not clip harshly.
vec3 tonemap(vec3 c) {
    return c / (1.0 + 0.18 * max(max(c.r, c.g), c.b));
}
float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}
float vnoise(vec2 p) {
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash12(i), hash12(i + vec2(1.0, 0.0)), u.x),
               mix(hash12(i + vec2(0.0, 1.0)), hash12(i + vec2(1.0, 1.0)), u.x), u.y);
}
"#;

/// Lit, optionally textured meshes (device models).
pub const MODEL_VS: &str = r#"
uniform mat4 u_mvp;
uniform mat4 u_model;
in vec3 a_pos;
in vec3 a_normal;
in vec2 a_uv;
in vec3 a_color;
out vec3 v_world;
out vec3 v_normal;
out vec2 v_uv;
out vec3 v_color;
void main() {
    vec4 w = u_model * vec4(a_pos, 1.0);
    v_world = w.xyz;
    v_normal = mat3(u_model) * a_normal;
    v_uv = a_uv;
    v_color = a_color;
    gl_Position = u_mvp * vec4(a_pos, 1.0);
}
"#;

pub const MODEL_FS: &str = r#"
uniform sampler2D u_tex;
uniform int u_use_tex;
uniform int u_use_vcolor;
uniform vec3 u_diffuse;
uniform float u_spec;
uniform float u_shininess;
uniform float u_alpha;
uniform vec3 u_sun_dir;
uniform vec3 u_sun_color;
uniform vec3 u_sky;
uniform vec3 u_ground;
uniform vec3 u_eye;
uniform vec3 u_fog_color;
uniform float u_fog_density;
uniform float u_highlight;
uniform vec3 u_highlight_color;
uniform float u_brightness;
in vec3 v_world;
in vec3 v_normal;
in vec2 v_uv;
in vec3 v_color;
out vec4 frag;
void main() {
    vec3 base = u_diffuse;
    float alpha = u_alpha;
    if (u_use_vcolor == 1) base = v_color;
    if (u_use_tex == 1) {
        vec4 t = texture(u_tex, v_uv);
        base = t.rgb;
        alpha *= t.a;
    }
    vec3 n = normalize(v_normal);
    if (!gl_FrontFacing) n = -n;
    vec3 v = normalize(u_eye - v_world);
    float ndl = max(dot(n, u_sun_dir), 0.0);
    vec3 hemi = mix(u_ground, u_sky, n.y * 0.5 + 0.5);
    vec3 h = normalize(v + u_sun_dir);
    float spec = pow(max(dot(n, h), 0.0), max(u_shininess, 1.0)) * u_spec;
    vec3 c = base * (hemi * 0.62 + u_sun_color * ndl * 0.9) + u_sun_color * spec * 0.6;
    float rim = pow(1.0 - max(dot(n, v), 0.0), 3.0);
    c += u_highlight_color * rim * u_highlight;
    float d = length(u_eye - v_world);
    float fog = 1.0 - exp(-d * u_fog_density);
    c = mix(c, u_fog_color, clamp(fog, 0.0, 1.0));
    frag = vec4(to_srgb(tonemap(c * u_brightness)), alpha);
}
"#;

/// Full-screen sky from the view ray: a panorama picture, or plain colors
/// that blend at the horizon.
pub const SKY_VS: &str = r#"
in vec2 a_pos;
out vec2 v_ndc;
void main() {
    v_ndc = a_pos;
    gl_Position = vec4(a_pos, 1.0, 1.0);
}
"#;

pub const SKY_FS: &str = r#"
uniform mat4 u_inv_vp;
uniform vec3 u_zenith;
uniform vec3 u_horizon;
uniform vec3 u_ground_haze;
uniform sampler2D u_panorama;
uniform int u_use_panorama;
uniform vec2 u_dome;
uniform vec3 u_dome_eye;
uniform float u_brightness;
in vec2 v_ndc;
out vec4 frag;
// Where in a picture that has a size the eye sees what lies in direction d.
// The dome is its radius and the height of its middle; the eye is as seen
// from the middle of its floor.  `direction` in `openvrx_config::dome` is the
// same for the processor.
vec3 seen_in_dome(vec3 eye, vec3 d) {
    float height = max(eye.y, 0.05);
    vec3 from = vec3(eye.x, height - u_dome.y, eye.z);
    float along = dot(from, d);
    float inside = along * along - dot(from, from) + u_dome.x * u_dome.x;
    float to_middle = sqrt(max(inside, 0.0));
    float near = -along - to_middle, far = -along + to_middle;
    float ground_at = height / max(-d.y, 1e-6);
    bool on_floor = d.y < 0.0 && ground_at >= near && ground_at <= far;
    vec3 seen = normalize(from + d * (on_floor ? ground_at : far));
    return inside < 0.0 || far < 0.0 ? d : seen;
}
void main() {
    vec4 p0 = u_inv_vp * vec4(v_ndc, -1.0, 1.0);
    vec4 p1 = u_inv_vp * vec4(v_ndc, 1.0, 1.0);
    vec3 dir = normalize(p1.xyz / p1.w - p0.xyz / p0.w);
    if (u_use_panorama == 1) {
        vec3 look = dir;
        if (u_dome.x > 0.0) dir = seen_in_dome(u_dome_eye, look);
        // Straight ahead (-z) is the picture's middle.
        vec2 uv = vec2(atan(dir.x, -dir.z) / 6.2831853 + 0.5, acos(clamp(dir.y, -1.0, 1.0)) / 3.1415927);
        // How far the picture is shrunk, from the direction: taken from the
        // place in the picture it would jump where its two ends meet.
        vec3 turned = fwidth(dir), plain = fwidth(look);
        // The dome's edge, for a camera outside, isn't something shrunk.
        if (fwidth(float(dir == look)) > 0.0) turned = plain;
        float texels = length(turned) * float(textureSize(u_panorama, 0).x) / 6.2831853;
        vec3 picture = textureLod(u_panorama, uv, log2(max(texels, 1.0))).rgb;
        frag = vec4(to_srgb(picture * u_brightness), 1.0);
        return;
    }
    float e = dir.y;
    vec3 col = mix(u_horizon, u_zenith, pow(clamp(e, 0.0, 1.0), 0.5));
    col = mix(col, u_ground_haze, smoothstep(0.0, -0.18, e));
    frag = vec4(to_srgb(tonemap(col * u_brightness)), 1.0);
}
"#;

/// The floor: sand with ripples, a fading grid, the glowing play area and
/// soft shadows under devices.
pub const GROUND_VS: &str = r#"
uniform mat4 u_vp;
in vec3 a_pos;
out vec3 v_world;
void main() {
    v_world = a_pos;
    gl_Position = u_vp * vec4(a_pos, 1.0);
}
"#;

pub const GROUND_FS: &str = r#"
uniform vec3 u_sand;
uniform vec3 u_sand_dark;
uniform vec3 u_grid_color;
uniform vec3 u_glow_color;
uniform vec3 u_sun_dir;
uniform vec3 u_sun_color;
uniform vec3 u_sky;
uniform vec3 u_eye;
uniform vec3 u_fog_color;
uniform float u_fog_density;
uniform float u_time;
uniform int u_grid;
uniform float u_grid_spacing;
uniform float u_brightness;
uniform int u_area;
uniform int u_plain;
uniform int u_picture;
uniform vec2 u_poly[32];
uniform int u_poly_n;
uniform vec3 u_blobs[16];
uniform int u_blob_n;
in vec3 v_world;
out vec4 frag;

float seg_dist(vec2 p, vec2 a, vec2 b) {
    vec2 pa = p - a, ba = b - a;
    float h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

void main() {
    vec2 p = v_world.xz;
    float dist = length(u_eye - v_world);
    vec3 base = u_sand;
    if (u_plain == 0) {
        // Wind ripples: stretched noise along one axis.
        float r = vnoise(vec2(p.x * 1.7 + p.y * 0.4, p.y * 6.0)) * 0.6 + vnoise(p * 0.35) * 0.4;
        base = mix(u_sand_dark, u_sand, 0.55 + 0.45 * r);
    }
    // Simple lambert with the floor normal (0, 1, 0).
    float ndl = max(u_sun_dir.y, 0.0);
    vec3 c = base * (u_sky * 0.5 + u_sun_color * ndl * 0.6);
    // A picture all around has a ground of its own: only what lies on the
    // floor is drawn over it.
    float cover = 1.0;
    if (u_picture == 1) {
        c = vec3(0.0);
        cover = 0.0;
    }

    // Soft contact shadows under devices.
    for (int i = 0; i < 16; i++) {
        if (i >= u_blob_n) break;
        vec3 b = u_blobs[i];
        float d = length(p - b.xy) / max(b.z, 0.01);
        float shadow = 0.38 * exp(-d * d * 2.2);
        c *= 1.0 - shadow;
        cover += (1.0 - cover) * shadow;
    }

    if (u_grid == 1) {
        vec2 q = p / u_grid_spacing;
        vec2 g = abs(fract(q - 0.5) - 0.5) / max(fwidth(q), vec2(1e-4));
        float line = 1.0 - min(min(g.x, g.y), 1.0);
        float fade = exp(-dist * 0.09);
        c = mix(c, u_grid_color, line * 0.35 * fade);
        cover += (1.0 - cover) * line * 0.35 * fade;
    }

    if (u_area == 1 && u_poly_n >= 3) {
        float d = 1e9;
        for (int i = 0; i < 32; i++) {
            if (i >= u_poly_n) break;
            vec2 a = u_poly[i];
            vec2 b = u_poly[(i + 1 == u_poly_n) ? 0 : i + 1];
            d = min(d, seg_dist(p, a, b));
        }
        float w = max(fwidth(d), 1e-4);
        float core = 1.0 - smoothstep(0.012, 0.012 + w * 1.5, d);
        float halo = exp(-d * 9.0) * 0.45;
        float pulse = 0.85 + 0.15 * sin(u_time * 1.4);
        c += u_glow_color * (core * 1.4 + halo) * pulse;
    }

    float fog = 1.0 - exp(-dist * u_fog_density);
    if (u_picture == 0) c = mix(c, u_fog_color, clamp(fog, 0.0, 1.0));
    frag = vec4(to_srgb(tonemap(c * u_brightness)), cover);
}
"#;
