/* gl4test: an OpenGL 4.6 core-profile program for opengl32_core, written the way Warcraft II
 * Remastered reaches GL (SDL2's WGL path): opengl32.dll loaded by name, a throwaway legacy
 * context to find the WGL extensions, wglCreateContextAttribsARB for 4.6 core, every entry point
 * through wglGetProcAddress (GetProcAddress on opengl32 as the fallback), and DSA only.
 *
 * Each frame draws the same picture, pixel-exact on any GL (NEAREST sampling, pixel-aligned
 * quads, exact clear colors, additive blending of 8-bit values):
 *   1. into a 64x64 R8UI framebuffer: an R8UI index image through a shader with uint vertex
 *      flags (glVertexArrayAttribIFormat), `out uint`, usampler2D, a non-constant global and
 *      implicit int/uint/float conversions;
 *   2. on framebuffer 0: that index image palettized (usampler2D + texelFetch of a palette),
 *      scaled 2x, its transform in a std140 uniform block with layout(binding=), samplers with
 *      layout(binding=) and a sampler object;
 *   3. a BGRA texture uploaded with UNPACK_ROW_LENGTH, drawn 4x with additive blending and a
 *      scissor box, from vertices written through glMapNamedBufferRange, indices from an element
 *      buffer, uniforms set with glProgramUniform*.
 * After frame 5 it writes what glReadPixels reads of framebuffer 0 to gl4test.ppm, and its log to
 * gl4test.log. Build: build.sh (zig, i386, no C runtime). */

#include <windows.h>

typedef unsigned int GLenum, GLuint, GLbitfield;
typedef int GLint, GLsizei;
typedef float GLfloat;
typedef unsigned char GLboolean;
typedef int GLintptr, GLsizeiptr;
typedef char GLchar;

#define W 320
#define H 240

/* ---- No C runtime. */
void *memset(void *d, int c, unsigned n) { unsigned char *p = d; while (n--) *p++ = (unsigned char)c; return d; }
void *memcpy(void *d, const void *s, unsigned n) { unsigned char *p = d; const unsigned char *q = s; while (n--) *p++ = *q++; return d; }
static unsigned slen(const char *s) { unsigned n = 0; while (s[n]) n++; return n; }

static HANDLE logf;
static void say(const char *s) {
    DWORD n;
    if (logf) WriteFile(logf, s, slen(s), &n, 0);
}
static void sayn(const char *s, int v) {
    char buf[16]; int i = 15; unsigned u = v < 0 ? -v : v;
    buf[i] = 0;
    do { buf[--i] = '0' + u % 10; u /= 10; } while (u);
    if (v < 0) buf[--i] = '-';
    say(s); say(buf + i); say("\n");
}

/* ---- GL entry points. */
#define GLFUNCS(X) \
    X(void, glClear, (GLbitfield)) \
    X(void, glClearColor, (GLfloat, GLfloat, GLfloat, GLfloat)) \
    X(void, glBlendEquation, (GLenum)) \
    X(void, glGetBooleanv, (GLenum, GLboolean *)) \
    X(void, glDeleteBuffers, (GLsizei, const GLuint *)) \
    X(void, glDeleteFramebuffers, (GLsizei, const GLuint *)) \
    X(void, glDeleteProgram, (GLuint)) \
    X(void, glDeleteTextures, (GLsizei, const GLuint *)) \
    X(void, glDeleteVertexArrays, (GLsizei, const GLuint *)) \
    X(void, glProgramUniform1f, (GLuint, GLint, GLfloat)) \
    X(void, glProgramUniform1ui, (GLuint, GLint, GLuint)) \
    X(void, glProgramUniform3f, (GLuint, GLint, GLfloat, GLfloat, GLfloat)) \
    X(void, glProgramUniform4fv, (GLuint, GLint, GLsizei, const GLfloat *)) \
    X(void, glEnable, (GLenum)) \
    X(void, glDisable, (GLenum)) \
    X(void, glViewport, (GLint, GLint, GLsizei, GLsizei)) \
    X(void, glScissor, (GLint, GLint, GLsizei, GLsizei)) \
    X(void, glBlendFunc, (GLenum, GLenum)) \
    X(void, glPixelStorei, (GLenum, GLint)) \
    X(void, glDrawElements, (GLenum, GLsizei, GLenum, const void *)) \
    X(void, glGetIntegerv, (GLenum, GLint *)) \
    X(const char *, glGetString, (GLenum)) \
    X(const char *, glGetStringi, (GLenum, GLuint)) \
    X(void, glReadPixels, (GLint, GLint, GLsizei, GLsizei, GLenum, GLenum, void *)) \
    X(GLuint, glCreateShader, (GLenum)) \
    X(void, glShaderSource, (GLuint, GLsizei, const GLchar *const *, const GLint *)) \
    X(void, glCompileShader, (GLuint)) \
    X(void, glGetShaderiv, (GLuint, GLenum, GLint *)) \
    X(void, glGetShaderInfoLog, (GLuint, GLsizei, GLsizei *, GLchar *)) \
    X(GLuint, glCreateProgram, (void)) \
    X(void, glAttachShader, (GLuint, GLuint)) \
    X(void, glDetachShader, (GLuint, GLuint)) \
    X(void, glDeleteShader, (GLuint)) \
    X(void, glLinkProgram, (GLuint)) \
    X(void, glGetProgramiv, (GLuint, GLenum, GLint *)) \
    X(void, glGetProgramInfoLog, (GLuint, GLsizei, GLsizei *, GLchar *)) \
    X(void, glUseProgram, (GLuint)) \
    X(GLint, glGetUniformLocation, (GLuint, const GLchar *)) \
    X(void, glProgramUniform2f, (GLuint, GLint, GLfloat, GLfloat)) \
    X(void, glProgramUniform2i, (GLuint, GLint, GLint, GLint)) \
    X(void, glProgramUniform1i, (GLuint, GLint, GLint)) \
    X(void, glProgramUniformMatrix4fv, (GLuint, GLint, GLsizei, GLboolean, const GLfloat *)) \
    X(void, glCreateBuffers, (GLsizei, GLuint *)) \
    X(void, glNamedBufferStorage, (GLuint, GLsizeiptr, const void *, GLbitfield)) \
    X(void, glNamedBufferSubData, (GLuint, GLintptr, GLsizeiptr, const void *)) \
    X(void *, glMapNamedBufferRange, (GLuint, GLintptr, GLsizeiptr, GLbitfield)) \
    X(GLboolean, glUnmapNamedBuffer, (GLuint)) \
    X(void, glBindBufferBase, (GLenum, GLuint, GLuint)) \
    X(void, glCreateVertexArrays, (GLsizei, GLuint *)) \
    X(void, glBindVertexArray, (GLuint)) \
    X(void, glEnableVertexArrayAttrib, (GLuint, GLuint)) \
    X(void, glVertexArrayAttribFormat, (GLuint, GLuint, GLint, GLenum, GLboolean, GLuint)) \
    X(void, glVertexArrayAttribIFormat, (GLuint, GLuint, GLint, GLenum, GLuint)) \
    X(void, glVertexArrayAttribBinding, (GLuint, GLuint, GLuint)) \
    X(void, glVertexArrayVertexBuffer, (GLuint, GLuint, GLuint, GLintptr, GLsizei)) \
    X(void, glVertexArrayElementBuffer, (GLuint, GLuint)) \
    X(void, glCreateTextures, (GLenum, GLsizei, GLuint *)) \
    X(void, glTextureStorage2D, (GLuint, GLsizei, GLenum, GLsizei, GLsizei)) \
    X(void, glTextureSubImage2D, (GLuint, GLint, GLint, GLint, GLsizei, GLsizei, GLenum, GLenum, const void *)) \
    X(void, glTextureParameteri, (GLuint, GLenum, GLint)) \
    X(void, glBindTextureUnit, (GLuint, GLuint)) \
    X(void, glCreateSamplers, (GLsizei, GLuint *)) \
    X(void, glSamplerParameteri, (GLuint, GLenum, GLint)) \
    X(void, glBindSampler, (GLuint, GLuint)) \
    X(void, glCreateFramebuffers, (GLsizei, GLuint *)) \
    X(void, glNamedFramebufferTexture, (GLuint, GLenum, GLuint, GLint)) \
    X(void, glBindFramebuffer, (GLenum, GLuint)) \
    X(void, glClearNamedFramebufferfv, (GLuint, GLenum, GLint, const GLfloat *)) \
    X(void, glClearNamedFramebufferuiv, (GLuint, GLenum, GLint, const GLuint *)) \
    X(GLenum, glCheckNamedFramebufferStatus, (GLuint, GLenum))

#define DECL(ret, name, args) typedef ret(WINAPI *PFN_##name) args; static PFN_##name name;
GLFUNCS(DECL)

typedef HGLRC(WINAPI *PFN_wglCreateContext)(HDC);
typedef BOOL(WINAPI *PFN_wglMakeCurrent)(HDC, HGLRC);
typedef BOOL(WINAPI *PFN_wglDeleteContext)(HGLRC);
typedef PROC(WINAPI *PFN_wglGetProcAddress)(LPCSTR);
typedef const char *(WINAPI *PFN_wglGetExtensionsStringARB)(HDC);
typedef HGLRC(WINAPI *PFN_wglCreateContextAttribsARB)(HDC, HGLRC, const int *);
typedef BOOL(WINAPI *PFN_wglChoosePixelFormatARB)(HDC, const int *, const FLOAT *, UINT, int *, UINT *);
typedef BOOL(WINAPI *PFN_wglSwapIntervalEXT)(int);

static HMODULE gl;
static PFN_wglGetProcAddress pwglGetProcAddress;
static int missing;

/* SDL's lookup: wglGetProcAddress, then the DLL's exports. */
static void *proc(const char *name) {
    void *p = (void *)pwglGetProcAddress(name);
    if (!p) p = (void *)GetProcAddress(gl, name);
    if (!p) { say("missing: "); say(name); say("\n"); missing++; }
    return p;
}

static const char *strstr_(const char *h, const char *n) {
    unsigned k = slen(n);
    for (; *h; h++) {
        unsigned i = 0;
        while (i < k && h[i] == n[i]) i++;
        if (i == k) return h;
    }
    return 0;
}

/* ---- Shaders (GLSL 4.60 core, as a GL 4.6 program writes them). */
static const char *VS_INDEX =
    "#version 460 core\n"
    "layout (location = 0) in vec2 inPos;\n"
    "layout (location = 1) in vec2 inUV;\n"
    "layout (location = 2) in uint inFlags;\n"
    "out vec2 uv;\n"
    "out flat uint flags;\n"
    "void main() { gl_Position = vec4(inPos, 0, 1); uv = inUV; flags = inFlags; }\n";
static const char *FS_INDEX =
    "#version 460 core\n"
    "precision mediump float;\n"
    "out uint outIndex;\n"
    "in vec2 uv;\n"
    "in flat uint flags;\n"
    "layout (binding = 1) uniform usampler2D indexImage;\n"
    "uniform ivec2 imageSize;\n"
    "uniform uint extra;\n"
    "bool remap = (flags & 0x1) != 0;\n"
    "uint shift = (flags >> 8) & 0xff;\n"
    "void main() {\n"
    "    uint c = texture(indexImage, uv).r;\n"
    "    ivec2 p = ivec2(floor(uv * imageSize));\n"
    "    if (remap && c >= 4) outIndex = c + shift; else outIndex = c + extra;\n"
    "    if ((p.x + p.y) % 16 == 0 && uv.x > 0) outIndex = 255;\n"
    "}\n";
static const char *VS_PAL =
    "#version 460 core\n"
    "layout (location = 0) in vec2 inPos;\n"
    "layout (location = 1) in vec2 inUV;\n"
    "layout (std140, binding = 0) uniform Frame { mat4 transform; vec4 tint; };\n"
    "out vec2 uv;\n"
    "void main() { gl_Position = transform * vec4(inPos, 0, 1); uv = inUV; }\n";
static const char *FS_PAL =
    "#version 460 core\n"
    "in vec2 uv;\n"
    "layout (location = 0) out vec4 color;\n"
    "layout (binding = 2) uniform usampler2D indices;\n"
    "layout (binding = 3) uniform sampler2D palette;\n"
    "layout (std140, binding = 0) uniform Frame { mat4 transform; vec4 tint; };\n"
    "void main() {\n"
    "    uint i = texture(indices, uv).r;\n"
    "    color = texelFetch(palette, ivec2(i, 0), 0) * tint;\n"
    "}\n";
static const char *VS_TEX =
    "#version 460 core\n"
    "layout (location = 0) in vec2 inPos;\n"
    "layout (location = 1) in vec2 inUV;\n"
    "uniform mat4 projection;\n"
    "uniform vec2 offset;\n"
    "out vec2 TexCoord;\n"
    "void main() { gl_Position = projection * vec4(inPos + offset, 0.0, 1.0); TexCoord = inUV; }\n";
static const char *FS_TEX =
    "#version 460 core\n"
    "out vec4 FragColor;\n"
    "in vec2 TexCoord;\n"
    "uniform sampler2D image;\n"
    "uniform float gain;\n"
    "uniform vec3 bias;\n"
    "uniform vec4 scale4;\n"
    "void main() { vec4 c = texture(image, TexCoord); FragColor = vec4(c.rgb * gain * scale4.rgb + bias, 1); }\n";

static GLuint shader(GLenum kind, const char *src) {
    GLuint s = glCreateShader(kind);
    GLint ok = 0;
    glShaderSource(s, 1, &src, 0);
    glCompileShader(s);
    glGetShaderiv(s, 0x8B81, &ok);
    if (!ok) {
        static char log[2048];
        glGetShaderInfoLog(s, sizeof log, 0, log);
        say("shader doesn't compile:\n"); say(log); say("\n");
    }
    return s;
}

static GLuint program(const char *vs, const char *fs) {
    GLuint p = glCreateProgram(), v = shader(0x8B31, vs), f = shader(0x8B30, fs);
    GLint ok = 0;
    glAttachShader(p, v);
    glAttachShader(p, f);
    glLinkProgram(p);
    glGetProgramiv(p, 0x8B82, &ok);
    if (!ok) {
        static char log[2048];
        glGetProgramInfoLog(p, sizeof log, 0, log);
        say("program doesn't link:\n"); say(log); say("\n");
    }
    glDetachShader(p, v);
    glDetachShader(p, f);
    glDeleteShader(v);
    glDeleteShader(f);
    return p;
}

/* Orthographic projection of pixels (0,0 bottom left) to clip space, column-major. */
static void ortho(float *m) {
    memset(m, 0, 64);
    m[0] = 2.0f / W; m[5] = 2.0f / H; m[10] = -1; m[15] = 1;
    m[12] = -1; m[13] = -1;
}

static LRESULT CALLBACK wndproc(HWND w, UINT msg, WPARAM wp, LPARAM lp) {
    if (msg == WM_CLOSE || msg == WM_DESTROY) { PostQuitMessage(0); return 0; }
    return DefWindowProcA(w, msg, wp, lp);
}

static unsigned char indexImage[64 * 64], palette[256 * 4], bgra[20 * 16 * 4], frame[W * H * 4];

void start(void) {
    logf = CreateFileA("gl4test.log", GENERIC_WRITE, FILE_SHARE_READ, 0, CREATE_ALWAYS, 0, 0);
    HINSTANCE inst = GetModuleHandleA(0);
    WNDCLASSA wc;
    memset(&wc, 0, sizeof wc);
    wc.style = CS_OWNDC;
    wc.lpfnWndProc = wndproc;
    wc.hInstance = inst;
    wc.lpszClassName = "gl4test";
    RegisterClassA(&wc);
    RECT r = {0, 0, W, H};
    AdjustWindowRect(&r, WS_OVERLAPPEDWINDOW, FALSE);
    HWND win = CreateWindowA("gl4test", "gl4test", WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0, 0,
                             r.right - r.left, r.bottom - r.top, 0, 0, inst, 0);
    HDC dc = GetDC(win);

    /* SDL_GL_LoadLibrary: opengl32 by name, WGL by GetProcAddress. */
    gl = LoadLibraryA("OPENGL32.DLL");
    if (!gl) { say("no opengl32\n"); ExitProcess(1); }
    pwglGetProcAddress = (PFN_wglGetProcAddress)GetProcAddress(gl, "wglGetProcAddress");
    PFN_wglCreateContext pwglCreateContext = (PFN_wglCreateContext)GetProcAddress(gl, "wglCreateContext");
    PFN_wglMakeCurrent pwglMakeCurrent = (PFN_wglMakeCurrent)GetProcAddress(gl, "wglMakeCurrent");
    PFN_wglDeleteContext pwglDeleteContext = (PFN_wglDeleteContext)GetProcAddress(gl, "wglDeleteContext");

    PIXELFORMATDESCRIPTOR pfd;
    memset(&pfd, 0, sizeof pfd);
    pfd.nSize = sizeof pfd;
    pfd.nVersion = 1;
    pfd.dwFlags = PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER;
    pfd.cColorBits = 24;
    pfd.cDepthBits = 24;
    pfd.cStencilBits = 8;

    /* SDL's WIN_GL_InitExtensions: a legacy context to ask for the WGL extensions. */
    SetPixelFormat(dc, ChoosePixelFormat(dc, &pfd), &pfd);
    HGLRC tmp = pwglCreateContext(dc);
    pwglMakeCurrent(dc, tmp);
    PFN_wglGetExtensionsStringARB getext = (PFN_wglGetExtensionsStringARB)pwglGetProcAddress("wglGetExtensionsStringARB");
    const char *ext = getext ? getext(dc) : "";
    say("WGL extensions: "); say(ext); say("\n");
    PFN_wglCreateContextAttribsARB create = (PFN_wglCreateContextAttribsARB)pwglGetProcAddress("wglCreateContextAttribsARB");
    PFN_wglChoosePixelFormatARB choose = (PFN_wglChoosePixelFormatARB)pwglGetProcAddress("wglChoosePixelFormatARB");
    PFN_wglSwapIntervalEXT swapint = (PFN_wglSwapIntervalEXT)pwglGetProcAddress("wglSwapIntervalEXT");
    pwglMakeCurrent(0, 0);
    pwglDeleteContext(tmp);
    if (!create || !strstr_(ext, "WGL_ARB_create_context_profile")) { say("no wglCreateContextAttribsARB\n"); ExitProcess(1); }
    if (choose) {
        int attrs[] = {0x2001, 1, 0x2010, 1, 0x2011, 1, 0x2013, 0x202B, 0x2014, 32, 0x2022, 24, 0x2023, 8, 0};
        int fmt = 0; UINT n = 0;
        if (choose(dc, attrs, 0, 1, &fmt, &n) && n) sayn("wglChoosePixelFormatARB: ", fmt);
    }

    /* SDL_GL_CreateContext with SDL_GL_CONTEXT_PROFILE_CORE, 4.6. */
    int attribs[] = {0x2091, 4, 0x2092, 6, 0x9126, 1, 0x2094, 0, 0};
    HGLRC ctx = create(dc, 0, attribs);
    if (!ctx || !pwglMakeCurrent(dc, ctx)) { say("no 4.6 core-profile context\n"); ExitProcess(1); }
    if (swapint) swapint(1);

#define LOAD(ret, name, args) name = (PFN_##name)proc(#name);
    GLFUNCS(LOAD)
    if (missing) { sayn("missing entry points: ", missing); ExitProcess(1); }
    GLint major = 0, minor = 0, next = 0;
    glGetIntegerv(0x821B, &major);
    glGetIntegerv(0x821C, &minor);
    glGetIntegerv(0x821D, &next);
    say("GL_VERSION: "); say(glGetString(0x1F02)); say("\n");
    say("GL_RENDERER: "); say(glGetString(0x1F01)); say("\n");
    say("GLSL: "); say(glGetString(0x8B8C)); say("\n");
    sayn("major ", major); sayn("minor ", minor); sayn("extensions ", next);
    if (next > 0) { say("first extension: "); say(glGetStringi(0x1F03, 0)); say("\n"); }
    if (major * 10 + minor < 46) { say("GL version below 4.6\n"); ExitProcess(1); }

    /* Pass 1 resources: the index image, an R8UI target. */
    for (int y = 0; y < 64; y++)
        for (int x = 0; x < 64; x++) indexImage[y * 64 + x] = (unsigned char)((x / 4 + (y / 4) * 3) % 16);
    GLuint tex[4], fb, sampler;
    glCreateTextures(0x0DE1, 4, tex); /* index image, target, palette, BGRA image */
    glTextureStorage2D(tex[0], 1, 0x8232 /* R8UI */, 64, 64);
    glPixelStorei(0x0CF5, 1);
    glTextureSubImage2D(tex[0], 0, 0, 0, 64, 64, 0x8D94 /* RED_INTEGER */, 0x1401, indexImage);
    glTextureStorage2D(tex[1], 1, 0x8232, 64, 64);
    for (int t = 0; t < 2; t++) {
        glTextureParameteri(tex[t], 0x2801, 0x2600); /* NEAREST */
        glTextureParameteri(tex[t], 0x2800, 0x2600);
    }
    glCreateFramebuffers(1, &fb);
    glNamedFramebufferTexture(fb, 0x8CE0, tex[1], 0);
    if (glCheckNamedFramebufferStatus(fb, 0x8D40) != 0x8CD5) say("framebuffer incomplete\n");

    for (int i = 0; i < 256; i++) {
        palette[4 * i] = (unsigned char)(i * 7);
        palette[4 * i + 1] = (unsigned char)(i * 13 + 40);
        palette[4 * i + 2] = (unsigned char)(i * 29 + 90);
        palette[4 * i + 3] = 255;
    }
    glTextureStorage2D(tex[2], 1, 0x8058 /* RGBA8 */, 256, 1);
    glPixelStorei(0x0CF5, 4);
    glTextureSubImage2D(tex[2], 0, 0, 0, 256, 1, 0x1908, 0x1401, palette);

    /* A 16x16 BGRA checker in rows of 20 pixels (UNPACK_ROW_LENGTH). */
    for (int y = 0; y < 16; y++)
        for (int x = 0; x < 20; x++) {
            unsigned char *p = bgra + 4 * (y * 20 + x);
            int on = ((x / 4) + (y / 4)) & 1;
            p[0] = on ? 200 : 20;  /* B */
            p[1] = (unsigned char)(x * 12); /* G */
            p[2] = on ? 30 : 160;  /* R */
            p[3] = 255;
        }
    glTextureStorage2D(tex[3], 1, 0x8058, 16, 16);
    glPixelStorei(0x0CF2, 20);
    glTextureSubImage2D(tex[3], 0, 0, 0, 16, 16, 0x80E1 /* BGRA */, 0x1401, bgra);
    glPixelStorei(0x0CF2, 0);
    glTextureParameteri(tex[3], 0x2801, 0x2600);
    glTextureParameteri(tex[3], 0x2800, 0x2600);

    glCreateSamplers(1, &sampler);
    glSamplerParameteri(sampler, 0x2801, 0x2600);
    glSamplerParameteri(sampler, 0x2800, 0x2600);
    glSamplerParameteri(sampler, 0x2802, 0x812F);
    glSamplerParameteri(sampler, 0x2803, 0x812F);

    GLuint pIndex = program(VS_INDEX, FS_INDEX), pPal = program(VS_PAL, FS_PAL), pTex = program(VS_TEX, FS_TEX);
    GLint lSize = glGetUniformLocation(pIndex, "imageSize");
    GLint lProj = glGetUniformLocation(pTex, "projection"), lOff = glGetUniformLocation(pTex, "offset");
    GLint lImage = glGetUniformLocation(pTex, "image"), lNone = glGetUniformLocation(pTex, "nothing");
    sayn("uniform imageSize ", lSize); sayn("uniform projection ", lProj); sayn("uniform offset ", lOff);
    sayn("uniform image ", lImage); sayn("uniform nothing ", lNone);
    glProgramUniform2i(pIndex, lSize, 64, 64);
    float m[16];
    ortho(m);
    glProgramUniformMatrix4fv(pTex, lProj, 1, 0, m);
    glProgramUniform2f(pTex, lOff, 200, 100);
    glProgramUniform1i(pTex, lImage, 5);
    float ones[4] = {1, 1, 1, 1};
    glProgramUniform1f(pTex, glGetUniformLocation(pTex, "gain"), 1);
    glProgramUniform3f(pTex, glGetUniformLocation(pTex, "bias"), 0, 0, 0);
    glProgramUniform4fv(pTex, glGetUniformLocation(pTex, "scale4"), 1, ones);
    glProgramUniform1ui(pIndex, glGetUniformLocation(pIndex, "extra"), 0);

    /* Objects made and deleted again. */
    {
        GLuint b, f, t, a, p = program(VS_TEX, FS_TEX);
        glCreateBuffers(1, &b);
        glNamedBufferStorage(b, 16, 0, 0);
        glCreateFramebuffers(1, &f);
        glCreateTextures(0x0DE1, 1, &t);
        glCreateVertexArrays(1, &a);
        glDeleteBuffers(1, &b);
        glDeleteFramebuffers(1, &f);
        glDeleteTextures(1, &t);
        glDeleteVertexArrays(1, &a);
        glDeleteProgram(p);
    }

    /* Buffers: interleaved vertices (pos, uv, flags) for the index pass; pixel-space quads
     * for the others; a uniform block (mat4, vec4); 6 indices. */
    struct { float x, y, u, v; GLuint flags; } quadIndex[4] = {
        {-1, -1, 0, 0, 1 | (40 << 8)}, {1, -1, 1, 0, 1 | (40 << 8)},
        {1, 1, 1, 1, 1 | (40 << 8)}, {-1, 1, 0, 1, 1 | (40 << 8)}};
    float quadPal[16] = {16, 56, 0, 0, 144, 56, 1, 0, 144, 184, 1, 1, 16, 184, 0, 1};
    unsigned short idx[6] = {0, 1, 2, 0, 2, 3};
    struct { float m[16]; float tint[4]; } frameBlock;
    ortho(frameBlock.m);
    frameBlock.tint[0] = frameBlock.tint[1] = frameBlock.tint[2] = frameBlock.tint[3] = 1;
    GLuint buf[5];
    glCreateBuffers(5, buf);
    glNamedBufferStorage(buf[0], sizeof quadIndex, quadIndex, 0);
    glNamedBufferStorage(buf[1], sizeof quadPal, 0, 0x100 /* DYNAMIC_STORAGE */);
    glNamedBufferSubData(buf[1], 0, sizeof quadPal, quadPal);
    glNamedBufferStorage(buf[2], 64, 0, 0x2 /* MAP_WRITE */);
    float *v = glMapNamedBufferRange(buf[2], 0, 64, 0x2 | 0x4 /* WRITE, INVALIDATE_RANGE */);
    if (v) {
        float q[16] = {0, 0, 0, 0, 64, 0, 1, 0, 64, 64, 1, 1, 0, 64, 0, 1};
        memcpy(v, q, sizeof q);
        glUnmapNamedBuffer(buf[2]);
    } else say("glMapNamedBufferRange failed\n");
    glNamedBufferStorage(buf[3], sizeof idx, idx, 0);
    glNamedBufferStorage(buf[4], sizeof frameBlock, &frameBlock, 0);

    GLuint vao[3];
    glCreateVertexArrays(3, vao);
    glVertexArrayVertexBuffer(vao[0], 0, buf[0], 0, sizeof quadIndex[0]);
    glVertexArrayAttribFormat(vao[0], 0, 2, 0x1406, 0, 0);
    glVertexArrayAttribFormat(vao[0], 1, 2, 0x1406, 0, 8);
    glVertexArrayAttribIFormat(vao[0], 2, 1, 0x1405, 16);
    for (int k = 0; k < 2; k++) {
        glVertexArrayVertexBuffer(vao[k + 1], 0, buf[k + 1], 0, 16);
        glVertexArrayAttribFormat(vao[k + 1], 0, 2, 0x1406, 0, 0);
        glVertexArrayAttribFormat(vao[k + 1], 1, 2, 0x1406, 0, 8);
    }
    for (int k = 0; k < 3; k++) {
        for (int a = 0; a < (k == 0 ? 3 : 2); a++) {
            glEnableVertexArrayAttrib(vao[k], a);
            glVertexArrayAttribBinding(vao[k], a, 0);
        }
        glVertexArrayElementBuffer(vao[k], buf[3]);
    }

    say("drawing\n");
    MSG msg;
    for (int n = 0;; n++) {
        while (PeekMessageA(&msg, 0, 0, 0, PM_REMOVE)) {
            if (msg.message == WM_QUIT) ExitProcess(0);
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
        }
        /* 1: the index image into the R8UI target. */
        GLuint zero[4] = {7, 0, 0, 0};
        glBindFramebuffer(0x8D40, fb);
        glViewport(0, 0, 64, 64);
        glClearNamedFramebufferuiv(fb, 0x1800, 0, zero);
        glUseProgram(pIndex);
        glBindTextureUnit(1, tex[0]);
        glBindSampler(1, sampler);
        glBindVertexArray(vao[0]);
        glDrawElements(4, 6, 0x1403, 0);

        /* 2: palettized onto framebuffer 0. */
        float bg[4] = {64 / 255.0f, 32 / 255.0f, 16 / 255.0f, 1};
        glBindFramebuffer(0x8D40, 0);
        glViewport(0, 0, W, H);
        if (n & 1) {
            glClearNamedFramebufferfv(0, 0x1800, 0, bg);
        } else {
            glClearColor(bg[0], bg[1], bg[2], bg[3]);
            glClear(0x4000);
        }
        glUseProgram(pPal);
        glBindBufferBase(0x8A11, 0, buf[4]);
        glBindTextureUnit(2, tex[1]);
        glBindTextureUnit(3, tex[2]);
        glBindSampler(2, sampler);
        glBindSampler(3, sampler);
        glBindVertexArray(vao[1]);
        glDrawElements(4, 6, 0x1403, 0);

        /* 3: the BGRA image, 4x, added, scissored. */
        glUseProgram(pTex);
        glBindTextureUnit(5, tex[3]);
        glEnable(0x0BE2);
        glBlendEquation(0x8006); /* FUNC_ADD */
        glBlendFunc(1, 1);
        if (n == 0) {
            GLboolean on = 0;
            glGetBooleanv(0x0BE2, &on);
            sayn("GL_BLEND enabled: ", on);
        }
        glEnable(0x0C11);
        glScissor(200, 100, 64, 48);
        glBindVertexArray(vao[2]);
        glDrawElements(4, 6, 0x1403, 0);
        glDisable(0x0C11);
        glDisable(0x0BE2);

        if (n == 5) {
            glReadPixels(0, 0, W, H, 0x1908, 0x1401, frame);
            HANDLE f = CreateFileA("gl4test.ppm", GENERIC_WRITE, 0, 0, CREATE_ALWAYS, 0, 0);
            DWORD k;
            WriteFile(f, "P6\n320 240\n255\n", 15, &k, 0);
            /* Rows top first; RGB. */
            for (int y = H - 1; y >= 0; y--) {
                static unsigned char row[W * 3];
                for (int x = 0; x < W; x++) memcpy(row + 3 * x, frame + 4 * (y * W + x), 3);
                WriteFile(f, row, sizeof row, &k, 0);
            }
            CloseHandle(f);
            say("wrote gl4test.ppm\n");
            FlushFileBuffers(logf);
        }
        SwapBuffers(dc);
    }
}
