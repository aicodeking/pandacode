import test from 'node:test';
import assert from 'node:assert/strict';
import { classifyRenderer } from '../src/gpu-renderer.ts';

test('software rasterizers are recognised in the strings real webviews report', () => {
  for (const renderer of [
    'ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero) (0x0000C0DE)), SwiftShader driver)',
    'Google SwiftShader',
    'ANGLE (Microsoft, Microsoft Basic Render Driver Direct3D11 vs_5_0 ps_5_0, D3D11)',
    'Microsoft Basic Render Driver',
    'llvmpipe (LLVM 15.0.7, 256 bits)',
    'Mesa/X.org, LLVMPIPE (LLVM 12.0.0, 256 bits)',
  ]) assert.equal(classifyRenderer(renderer), 'software', renderer);
});

test('GPU drivers stay hardware, and a missing renderer says nothing', () => {
  for (const renderer of [
    'ANGLE (Apple, ANGLE Metal Renderer: Apple M4 Max, Unspecified Version)',
    'Apple GPU',
    'ANGLE (Intel, Intel(R) UHD Graphics 620 Direct3D11 vs_5_0 ps_5_0, D3D11)',
    'ANGLE (NVIDIA, NVIDIA GeForce RTX 3060 Direct3D11 vs_5_0 ps_5_0, D3D11)',
    'Mesa Intel(R) Xe Graphics (TGL GT2)',
    'WebKit WebGL',
  ]) assert.equal(classifyRenderer(renderer), 'hardware', renderer);
  for (const renderer of [null, undefined, '', '   ', 42]) assert.equal(classifyRenderer(renderer), 'unknown');
});
