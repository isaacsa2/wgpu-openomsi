// SPDX-License-Identifier: MIT OR Apache-2.0
// Standalone diagnostic, not a wgpu backend. Build using MSVC and the Windows SDK.
#include <d3d11.h>
#include <d3dcompiler.h>
#include <wrl/client.h>
#include <chrono>
#include <cstdio>
#include <cstring>
using Microsoft::WRL::ComPtr;
using Clock = std::chrono::steady_clock;
static double ms(Clock::time_point t) {
    return std::chrono::duration<double, std::milli>(Clock::now()-t).count();
}
static bool ok(HRESULT hr, const char* stage) {
    if (SUCCEEDED(hr)) return true;
    std::fprintf(stderr, "%s failed: 0x%08lx\n", stage, static_cast<unsigned long>(hr));
    return false;
}
int main(int argc, char** argv) {
    if (argc != 2 || (std::strcmp(argv[1],"hardware") && std::strcmp(argv[1],"warp"))) return 2;
    bool warp = !std::strcmp(argv[1],"warp");
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    D3D_FEATURE_LEVEL requested = D3D_FEATURE_LEVEL_11_0, actual{};
    auto t = Clock::now();
    if (!ok(D3D11CreateDevice(nullptr, warp ? D3D_DRIVER_TYPE_WARP : D3D_DRIVER_TYPE_HARDWARE,
        nullptr, 0, &requested, 1, D3D11_SDK_VERSION, &device, &actual, &context), "device")) return 1;
    double device_ms = ms(t);
    const char* source = R"(
float4 vs(uint i : SV_VertexID) : SV_Position {
    float2 p[3] = {float2(-1,-1),float2(-1,3),float2(3,-1)};
    return float4(p[i],0,1);
}
float4 ps() : SV_Target { return float4(1,0,1,1); }
)";
    ComPtr<ID3DBlob> vs, ps, errors;
    t = Clock::now();
    if (!ok(D3DCompile(source, std::strlen(source), nullptr,nullptr,nullptr,"vs","vs_5_0",
        D3DCOMPILE_OPTIMIZATION_LEVEL3,0,&vs,&errors),"FXC VS")) return 1;
    errors.Reset();
    if (!ok(D3DCompile(source, std::strlen(source), nullptr,nullptr,nullptr,"ps","ps_5_0",
        D3DCOMPILE_OPTIMIZATION_LEVEL3,0,&ps,&errors),"FXC PS")) return 1;
    double shader_ms = ms(t);
    ComPtr<ID3D11VertexShader> vertex;
    ComPtr<ID3D11PixelShader> pixel;
    if (!ok(device->CreateVertexShader(vs->GetBufferPointer(),vs->GetBufferSize(),nullptr,&vertex),"VS")) return 1;
    if (!ok(device->CreatePixelShader(ps->GetBufferPointer(),ps->GetBufferSize(),nullptr,&pixel),"PS")) return 1;
    D3D11_TEXTURE2D_DESC desc{};
    desc.Width=desc.Height=16; desc.MipLevels=desc.ArraySize=1;
    desc.Format=DXGI_FORMAT_R8G8B8A8_UNORM; desc.SampleDesc.Count=1;
    desc.BindFlags=D3D11_BIND_RENDER_TARGET;
    ComPtr<ID3D11Texture2D> target, staging;
    ComPtr<ID3D11RenderTargetView> rtv;
    if (!ok(device->CreateTexture2D(&desc,nullptr,&target),"target")) return 1;
    if (!ok(device->CreateRenderTargetView(target.Get(),nullptr,&rtv),"RTV")) return 1;
    desc.BindFlags=0; desc.Usage=D3D11_USAGE_STAGING; desc.CPUAccessFlags=D3D11_CPU_ACCESS_READ;
    if (!ok(device->CreateTexture2D(&desc,nullptr,&staging),"staging")) return 1;
    D3D11_VIEWPORT viewport{0,0,16,16,0,1};
    ID3D11RenderTargetView* view=rtv.Get();
    context->OMSetRenderTargets(1,&view,nullptr);
    context->RSSetViewports(1,&viewport);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context->VSSetShader(vertex.Get(),nullptr,0); context->PSSetShader(pixel.Get(),nullptr,0);
    const float clear[4]={0,0,0,1};
    context->ClearRenderTargetView(view,clear);
    t=Clock::now();
    context->Draw(3,0);
    context->OMSetRenderTargets(0,nullptr,nullptr);
    context->CopyResource(staging.Get(),target.Get());
    D3D11_MAPPED_SUBRESOURCE map{};
    if (!ok(context->Map(staging.Get(),0,D3D11_MAP_READ,0,&map),"readback")) return 1;
    double draw_readback_ms=ms(t);
    auto p=static_cast<const unsigned char*>(map.pData)+8*map.RowPitch+8*4;
    bool pass=p[0]==255 && p[1]==0 && p[2]==255 && p[3]==255;
    context->Unmap(staging.Get(),0);
    if (!ok(device->GetDeviceRemovedReason(),"device status")) return 1;
    std::printf("{\"mode\":\"%s\",\"feature_level\":%u,\"device_ms\":%.3f,\"fxc_ms\":%.3f,\"draw_readback_ms\":%.3f,\"pixel_ok\":%s}\n",
        argv[1],static_cast<unsigned>(actual),device_ms,shader_ms,draw_readback_ms,pass?"true":"false");
    return pass?0:1;
}
