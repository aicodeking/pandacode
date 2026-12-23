import assert from 'node:assert/strict';
import test from 'node:test';
import { checkMinimumMacOS, macosSigning } from './build.mjs';

test('official macOS builds require a Developer ID signing identity', () => {
  for (const required of ['1', 'true']) {
    for (const identity of [undefined, '   ', '-']) {
      assert.throws(() => macosSigning({
        PANDACODE_REQUIRE_APPLE_SIGNING: required,
        APPLE_SIGNING_IDENTITY: identity,
      }), /official macOS builds require APPLE_SIGNING_IDENTITY.*notarization credentials/i);
    }
  }
});

test('official macOS builds require notarization credentials for Developer ID', () => {
  const identity = 'Developer ID Application: Example (TEAMID)';
  const env = { PANDACODE_REQUIRE_APPLE_SIGNING: '1', APPLE_SIGNING_IDENTITY: identity };
  assert.throws(() => macosSigning(env), /must be notarized/);
  assert.deepEqual(macosSigning({
    ...env,
    APPLE_API_KEY: 'KEYID',
    APPLE_API_ISSUER: 'issuer',
    APPLE_API_KEY_PATH: '/example/AuthKey_KEYID.p8',
  }), { mode: 'developer-id', identity });
});

test('local and fork macOS builds default to ad-hoc signing', () => {
  const adhoc = { mode: 'adhoc', identity: '-' };
  assert.deepEqual(macosSigning({}), adhoc);
  assert.deepEqual(macosSigning({ APPLE_SIGNING_IDENTITY: '-' }), adhoc);
  assert.deepEqual(macosSigning({ PANDACODE_REQUIRE_APPLE_SIGNING: 'false' }), adhoc);
});

// Recorded from `xcrun dyld_info -platform -fixups`, shortened. The strong arm64 output is the
// speech helper built without a deployment target, the weak one the same helper built for 12.0.
// The x86_64 output is a small Metal program built for 12.0.
const fixups = (arch, minos, binds) => `pandacode-speech [${arch}]:
    -platform:
        platform     minOS      sdk
           macOS     ${minos}      27.0${"   "}
    -fixups:
        segment         section          address             type   target
        __DATA_CONST    __mod_init_func  0x1002EC000         rebase  0x100044AE8
${binds}
`;
const strong = `        __DATA_CONST    __got            0x1002F3E60           bind  libSystem/___error
        __DATA          __objc_classrefs 0x1002F8A88           bind  Metal/_OBJC_CLASS_$_MTLResidencySetDescriptor`;
const weak = `        __DATA_CONST    __const          0x1002F27A8           bind  libc++/__ZNSt3__113basic_istreamIcNS_11char_traitsIcEEED1Ev
        __DATA          __objc_classrefs 0x1002FC2F0           bind  Metal/_OBJC_CLASS_$_MTLResidencySetDescriptor [weak-import]`;
const intelWeak = `        __DATA          __objc_classrefs 0x100003088           bind  Metal/_OBJC_CLASS_$_MTLResidencySetDescriptor [weak-import]
        __DATA          __la_symbol_ptr  0x100003000      lazy-bind  Foundation/_NSLog`;

test('helpers with a newer minimum macOS or a strong bind to a newer symbol are rejected', () => {
  const check = (output, minimum = '12.0') => checkMinimumMacOS(output, minimum, 'helper');
  check(fixups('arm64', '12.0', weak));
  check(fixups('x86_64', '12.0', intelWeak));
  check(fixups('arm64', '15.0', strong), '15.0');
  assert.throws(() => check(fixups('arm64', '11.0', strong)), /cannot start before macOS 15\.0.*MTLResidencySetDescriptor/);
  assert.throws(() => check(fixups('x86_64', '12.0', intelWeak.replace(' [weak-import]', ''))), /MTLResidencySetDescriptor/);
  assert.throws(() => check(fixups('arm64', '12.0', weak.replace('__ZNSt3__113basic_istreamIcNS_11char_traitsIcEEED1Ev', '__ZTVNSt3__117bad_function_callE'))), /15\.4.*bad_function_call/);
  assert.throws(() => check(fixups('x86_64', '12.0', intelWeak.replace('Foundation/_NSLog', 'libc++/__ZNSt3__122__libcpp_verbose_abortEPKcz'))), /13\.3.*verbose_abort/);
  assert.throws(() => check(fixups('arm64', '27.0', weak)), /needs macOS 27\.0/);
  assert.throws(() => check(fixups('arm64', '12.0.1', weak)), /needs macOS 12\.0\.1/);
  check(fixups('arm64', '9.0', weak), '12.0');
  for (const output of ['', fixups('arm64', '12.0', ''), weak]) assert.throws(() => check(output), /Could not read/);
});
