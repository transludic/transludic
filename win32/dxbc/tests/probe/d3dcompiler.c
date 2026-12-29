/* d3dcompiler.c: what Microsoft's D3DCompiler_43.dll (June 2010) says about shaders, the oracle of
 * win32/dxbc's tests. run.py checks the DLL's sha256, builds this as a 64-bit program and runs it
 * under Wine with the environment lines filled in. Nothing here comes from our decoder.
 *
 * DXBC_DIR\jobs.txt has one job a line, fields separated by tabs:
 *   C <name> <target> <entry> <flags> <file.hlsl>   compile, then as D
 *   D <name> <file.dxbc>                            disassemble and reflect
 *   E <name> <file>                                 copy a file (checks file access, loads no DLL)
 * It writes <name>.dxbc (C), <name>.asm (D3DDisassemble's text) and <name>.refl to DXBC_DIR.
 *
 * The DLL is loaded by its full path. Wine has a DLL of the same name, which it loads in place of the
 * file unless WINEDLLOVERRIDES says "native", and which then answers with the file's path from
 * GetModuleFileName and a version resource that says Microsoft. So the run stops unless the headers
 * of the module in memory are the file's own, and unless each compiled shader names Microsoft's
 * compiler as its creator. */
#define COBJMACROS
#define INITGUID
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "d3dcompiler.h"

typedef HRESULT (WINAPI *reflect_fn)(const void *, SIZE_T, REFIID, void **);

static pD3DCompile compile;
static pD3DDisassemble disassemble;
static reflect_fn reflect;
static char dir[1024];

static void path_of(char *out, const char *name, const char *ext)
{
    snprintf(out, 2048, "%s\\%s%s", dir, name, ext);
}

static void *read_file(const char *path, unsigned int *size)
{
    FILE *f = fopen(path, "rb");
    long n;
    char *p;

    if (!f) return NULL;
    fseek(f, 0, SEEK_END);
    n = ftell(f);
    fseek(f, 0, SEEK_SET);
    p = malloc(n + 1);
    *size = (unsigned int)fread(p, 1, n, f);
    p[*size] = 0;
    fclose(f);
    return p;
}

static int write_file(const char *name, const char *ext, const void *data, size_t size)
{
    char path[2048];
    FILE *f;
    size_t n;

    path_of(path, name, ext);
    if (!(f = fopen(path, "wb"))) return 0;
    n = fwrite(data, 1, size, f);
    return !fclose(f) && n == size;
}

/* StringFileInfo's value of `key` in the module's version resource ("" when absent). The resource
 * is read directly: this program links only kernel32, ntdll and msvcrt. */
static void version_string(HMODULE mod, const WCHAR *key, char *out, unsigned int max)
{
    HRSRC res = FindResourceW(mod, (const WCHAR *)1, (const WCHAR *)16);
    const WCHAR *w = res ? LockResource(LoadResource(mod, res)) : NULL;
    unsigned int n = res ? SizeofResource(mod, res) / 2 : 0, len = 0, i, j;

    out[0] = 0;
    while (key[len]) len++;
    for (i = 0; w && i + len + 1 < n; i++)
    {
        for (j = 0; j < len && w[i + j] == key[j]; j++) ;
        if (j < len || w[i + len]) continue;
        i += len + 1;
        while (i < n && !w[i]) i++;
        for (j = 0; j + 1 < max && i + j < n && w[i + j]; j++) out[j] = (char)w[i + j];
        out[j] = 0;
        return;
    }
}

/* Whether the loaded module is the file: the same headers but for the image base the loader sets. */
static int is_file(HMODULE mod, const char *path)
{
    const unsigned char *mem = (const unsigned char *)mod;
    const IMAGE_NT_HEADERS64 *nt;
    unsigned int size = 0, i, headers, base, bad = 0;
    unsigned char *file = read_file(path, &size);

    if (!file || size < 0x400) return 0;
    nt = (const IMAGE_NT_HEADERS64 *)(file + ((IMAGE_DOS_HEADER *)file)->e_lfanew);
    headers = nt->OptionalHeader.SizeOfHeaders;
    base = (unsigned int)((const unsigned char *)&nt->OptionalHeader.ImageBase - file);
    for (i = 0; i < headers && i < size; i++)
        if (mem[i] != file[i] && !(i >= base && i < base + 8)) bad++;
    printf("headers %u bytes, %u differ from the file, timestamp %08lx, wine marker %s\n", headers, bad,
            nt->FileHeader.TimeDateStamp, memcmp(mem + 0x40, "Wine ", 5) ? "no" : "yes");
    free(file);
    return !bad && memcmp(mem + 0x40, "Wine ", 5);
}

static int load_dll(const char *path)
{
    static const WCHAR company[] = {'C','o','m','p','a','n','y','N','a','m','e',0};
    static const WCHAR version[] = {'F','i','l','e','V','e','r','s','i','o','n',0};
    char real[1024], who[128], ver[128];
    HMODULE mod = LoadLibraryA(path);

    if (!mod)
    {
        printf("LoadLibrary %s failed, error %lu\n", path, GetLastError());
        return 0;
    }
    GetModuleFileNameA(mod, real, sizeof(real));
    version_string(mod, company, who, sizeof(who));
    version_string(mod, version, ver, sizeof(ver));
    printf("module %s\ncompany %s\nversion %s\n", real, who, ver);
    if (!is_file(mod, path) || _stricmp(real, path) || strncmp(who, "Microsoft", 9))
    {
        printf("refused: not the Microsoft file asked for\n");
        return 0;
    }
    compile = (pD3DCompile)GetProcAddress(mod, "D3DCompile");
    disassemble = (pD3DDisassemble)GetProcAddress(mod, "D3DDisassemble");
    reflect = (reflect_fn)GetProcAddress(mod, "D3DReflect");
    return compile && disassemble && reflect;
}

static void print_type(FILE *f, ID3D11ShaderReflectionType *t, const char *member, unsigned int depth)
{
    D3D11_SHADER_TYPE_DESC d;
    ID3D11ShaderReflectionType *o;
    unsigned int i, n;

    memset(&d, 0, sizeof(d));
    if (!t || depth > 16 || FAILED(t->lpVtbl->GetDesc(t, &d))) return;
    fprintf(f, "type %u|%s|%u|%u|%u|%u|%u|%u|%u|%s\n", depth, member, d.Class, d.Type, d.Rows,
            d.Columns, d.Elements, d.Members, d.Offset, d.Name ? d.Name : "");
    memset(&d, 0, sizeof(d));
    if ((o = t->lpVtbl->GetSubType(t)) && SUCCEEDED(o->lpVtbl->GetDesc(o, &d)))
        fprintf(f, "sub %u|%s\n", depth, d.Name ? d.Name : "");
    memset(&d, 0, sizeof(d));
    if ((o = t->lpVtbl->GetBaseClass(t)) && SUCCEEDED(o->lpVtbl->GetDesc(o, &d)))
        fprintf(f, "base %u|%s\n", depth, d.Name ? d.Name : "");
    n = t->lpVtbl->GetNumInterfaces(t);
    for (i = 0; i < n && i < 64; i++)
    {
        memset(&d, 0, sizeof(d));
        if ((o = t->lpVtbl->GetInterfaceByIndex(t, i)) && SUCCEEDED(o->lpVtbl->GetDesc(o, &d)))
            fprintf(f, "interface %u|%s\n", depth, d.Name ? d.Name : "");
    }
    memset(&d, 0, sizeof(d));
    t->lpVtbl->GetDesc(t, &d);
    for (i = 0; i < d.Members; i++)
    {
        const char *name = t->lpVtbl->GetMemberTypeName(t, i);
        print_type(f, t->lpVtbl->GetMemberTypeByIndex(t, i), name ? name : "", depth + 1);
    }
}

static void print_params(FILE *f, ID3D11ShaderReflection *r, const char *what, unsigned int n)
{
    /* The header's structure is a later one, with a field more than 43 fills in. */
    union { D3D11_SIGNATURE_PARAMETER_DESC d; BYTE room[128]; } u;
    unsigned int i;
    HRESULT hr;

    for (i = 0; i < n; i++)
    {
        memset(&u, 0, sizeof(u));
        if (what[0] == 'i') hr = r->lpVtbl->GetInputParameterDesc(r, i, &u.d);
        else if (what[0] == 'o') hr = r->lpVtbl->GetOutputParameterDesc(r, i, &u.d);
        else hr = r->lpVtbl->GetPatchConstantParameterDesc(r, i, &u.d);
        if (FAILED(hr)) { fprintf(f, "%s failed %#lx\n", what, hr); continue; }
        fprintf(f, "%s %s|%u|%u|%u|%u|%u|%u|%u\n", what, u.d.SemanticName, u.d.SemanticIndex,
                u.d.Register, u.d.SystemValueType, u.d.ComponentType, u.d.Mask, u.d.ReadWriteMask,
                u.d.Stream);
    }
}

static HRESULT do_reflect(const char *name, const void *data, unsigned int size)
{
    ID3D11ShaderReflection *r = NULL;
    D3D11_SHADER_DESC d;
    char path[2048];
    unsigned int i, j, k, x = 0, y = 0, z = 0;
    HRESULT hr = reflect(data, size, &IID_ID3D11ShaderReflection_v43, (void **)&r);
    FILE *f;

    if (FAILED(hr)) return hr;
    path_of(path, name, ".refl");
    if (!(f = fopen(path, "wb"))) return E_FAIL;
    memset(&d, 0, sizeof(d));
    r->lpVtbl->GetDesc(r, &d);
    fprintf(f, "creator %s\n", d.Creator ? d.Creator : "");
#define F(field) fprintf(f, "desc " #field " %u\n", (unsigned int)d.field)
    F(Version); F(Flags); F(ConstantBuffers); F(BoundResources); F(InputParameters);
    F(OutputParameters); F(PatchConstantParameters); F(InstructionCount); F(TempRegisterCount);
    F(TempArrayCount); F(DefCount); F(DclCount); F(TextureNormalInstructions);
    F(TextureLoadInstructions); F(TextureCompInstructions); F(TextureBiasInstructions);
    F(TextureGradientInstructions); F(FloatInstructionCount); F(IntInstructionCount);
    F(UintInstructionCount); F(StaticFlowControlCount); F(DynamicFlowControlCount);
    F(MacroInstructionCount); F(ArrayInstructionCount); F(CutInstructionCount);
    F(EmitInstructionCount); F(GSOutputTopology); F(GSMaxOutputVertexCount); F(InputPrimitive);
    F(cGSInstanceCount); F(cControlPoints); F(HSOutputPrimitive); F(HSPartitioning);
    F(TessellatorDomain); F(cBarrierInstructions); F(cInterlockedInstructions);
    F(cTextureStoreInstructions);
#undef F
    fprintf(f, "desc Mov %u\n", r->lpVtbl->GetMovInstructionCount(r));
    fprintf(f, "desc Movc %u\n", r->lpVtbl->GetMovcInstructionCount(r));
    fprintf(f, "desc Conversion %u\n", r->lpVtbl->GetConversionInstructionCount(r));
    fprintf(f, "desc Bitwise %u\n", r->lpVtbl->GetBitwiseInstructionCount(r));
    fprintf(f, "desc GSInputPrimitive %u\n", (unsigned int)r->lpVtbl->GetGSInputPrimitive(r));
    fprintf(f, "desc SampleFrequency %u\n", !!r->lpVtbl->IsSampleFrequencyShader(r));
    fprintf(f, "desc InterfaceSlots %u\n", r->lpVtbl->GetNumInterfaceSlots(r));
    r->lpVtbl->GetThreadGroupSize(r, &x, &y, &z);
    fprintf(f, "desc ThreadGroup %u,%u,%u\n", x, y, z);
    /* (GetRequiresFlags came with a later DLL: this one's interface ends here.) */
    print_params(f, r, "in", d.InputParameters);
    print_params(f, r, "out", d.OutputParameters);
    print_params(f, r, "patch", d.PatchConstantParameters);
    for (i = 0; i < d.BoundResources; i++)
    {
        D3D11_SHADER_INPUT_BIND_DESC b;
        memset(&b, 0, sizeof(b));
        r->lpVtbl->GetResourceBindingDesc(r, i, &b);
        fprintf(f, "bind %s|%u|%u|%u|%u|%u|%u|%u\n", b.Name, b.Type, b.BindPoint, b.BindCount,
                b.uFlags, b.ReturnType, b.Dimension, b.NumSamples);
    }
    for (i = 0; i < d.ConstantBuffers; i++)
    {
        ID3D11ShaderReflectionConstantBuffer *cb = r->lpVtbl->GetConstantBufferByIndex(r, i);
        D3D11_SHADER_BUFFER_DESC c;
        memset(&c, 0, sizeof(c));
        cb->lpVtbl->GetDesc(cb, &c);
        fprintf(f, "cb %s|%u|%u|%u|%u\n", c.Name ? c.Name : "", c.Type, c.Variables, c.Size, c.uFlags);
        for (j = 0; j < c.Variables; j++)
        {
            ID3D11ShaderReflectionVariable *v = cb->lpVtbl->GetVariableByIndex(cb, j);
            D3D11_SHADER_VARIABLE_DESC w;
            memset(&w, 0, sizeof(w));
            v->lpVtbl->GetDesc(v, &w);
            fprintf(f, "var %s|%u|%u|%u|%u|%u|%u|%u|", w.Name ? w.Name : "", w.StartOffset, w.Size,
                    w.uFlags, w.StartTexture, w.TextureSize, w.StartSampler, w.SamplerSize);
            for (k = 0; w.DefaultValue && k < w.Size; k++)
                fprintf(f, "%02x", ((const BYTE *)w.DefaultValue)[k]);
            fprintf(f, "\n");
            print_type(f, v->lpVtbl->GetType(v), "", 0);
        }
    }
    fclose(f);
    r->lpVtbl->Release(r);
    return S_OK;
}

static int describe(const char *name, const void *data, unsigned int size)
{
    ID3DBlob *text = NULL;
    HRESULT hr = disassemble(data, size, 0, NULL, &text), hr2;
    int ok = 0;

    if (SUCCEEDED(hr))
    {
        const char *p = ID3D10Blob_GetBufferPointer(text);
        ok = write_file(name, ".asm", p, strlen(p));
        ID3D10Blob_Release(text);
    }
    hr2 = do_reflect(name, data, size);
    if (FAILED(hr) || FAILED(hr2) || !ok)
        printf("%s: disassemble %#lx reflect %#lx written %d\n", name, hr, hr2, ok);
    return SUCCEEDED(hr) && SUCCEEDED(hr2) && ok;
}

int main(void)
{
    const char *d = getenv("DXBC_DIR"), *dll = getenv("DXBC_DLL");
    unsigned int size, done = 0, bad = 0;
    char path[2048], *jobs, *line, *next;

    if (!d || strlen(d) >= sizeof(dir)) { printf("DXBC_DIR isn't set\n"); return 2; }
    strcpy(dir, d);
    path_of(path, "jobs", ".txt");
    if (!(jobs = read_file(path, &size))) { printf("can't read %s\n", path); return 2; }
    if (dll && *dll && !load_dll(dll)) return 3;
    for (line = jobs; line && *line; line = next)
    {
        char *f[6] = {0}, *p = line;
        unsigned int n = 0, len;
        void *data;
        int ok = 0;

        if ((next = strchr(line, '\n'))) *next++ = 0;
        if ((p = strchr(line, '\r'))) *p = 0;
        for (p = line; p && n < 6; n++) { f[n] = p; if ((p = strchr(p, '\t'))) *p++ = 0; }
        if (n < 3) continue;
        if (f[0][0] != 'E' && !compile) { printf("%s: no DLL loaded\n", f[1]); bad++; continue; }
        path_of(path, f[f[0][0] == 'C' ? 5 : 2], "");
        if (f[0][0] == 'C' && n != 6) { printf("%s: a C job has 6 fields\n", f[1]); bad++; continue; }
        if (!(data = read_file(path, &len))) { printf("can't read %s\n", path); bad++; continue; }
        if (f[0][0] == 'E') ok = write_file(f[1], ".copy", data, len);
        else if (f[0][0] == 'D') ok = describe(f[1], data, len);
        else if (f[0][0] == 'C')
        {
            ID3DBlob *code = NULL, *err = NULL;
            char cwd[1024];
            HRESULT hr;
            /* debug information holds the full source path: a directory that is the same everywhere */
            GetCurrentDirectoryA(sizeof(cwd), cwd);
            SetCurrentDirectoryA("C:\\");
            hr = compile(data, len, f[5], NULL, NULL, f[3], f[2], strtoul(f[4], NULL, 0), 0,
                    &code, &err);
            SetCurrentDirectoryA(cwd);
            if (FAILED(hr))
                printf("%s: compile %#lx %s\n", f[1], hr,
                        err ? (const char *)ID3D10Blob_GetBufferPointer(err) : "");
            else
            {
                const void *b = ID3D10Blob_GetBufferPointer(code);
                unsigned int s = (unsigned int)ID3D10Blob_GetBufferSize(code);
                ok = write_file(f[1], ".dxbc", b, s) && describe(f[1], b, s);
            }
            if (err) ID3D10Blob_Release(err);
            if (code) ID3D10Blob_Release(code);
        }
        free(data);
        fflush(NULL); /* a crash in a later job keeps this one's lines */
        if (ok) done++;
        else bad++;
    }
    printf("done %u bad %u\n", done, bad);
    return bad != 0;
}
