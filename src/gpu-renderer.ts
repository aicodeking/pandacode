/** Software WebGL (#522, #571): with no usable GPU driver the webview rasterizes on the CPU, where the live sky and
 * every glass blur cost whole frames. Spotted once at launch from the WebGL renderer string; main.ts then sets
 * `html[data-costly-paint]` (the solid glass in motion.css) before anything paints and never starts the sky. */

/** Renderer names of CPU rasterizers: Chrome/WebView2's SwiftShader, Windows' fallback adapter, Mesa's llvmpipe. */
const SOFTWARE_RENDERERS = [/swiftshader/i, /microsoft basic render driver/i, /llvmpipe/i];
/** WEBGL_debug_renderer_info's UNMASKED_RENDERER_WEBGL. */
const UNMASKED_RENDERER = 0x9246;

export type RendererKind = 'software' | 'hardware' | 'unknown';

/** Classifies a WebGL renderer string; an empty or missing one says nothing. */
export function classifyRenderer(renderer: string | null | undefined): RendererKind {
  const name = typeof renderer === 'string' ? renderer.trim() : '';
  if (!name) return 'unknown';
  return SOFTWARE_RENDERERS.some(pattern => pattern.test(name)) ? 'software' : 'hardware';
}

/** The unmasked renderer string from a throwaway context, which is released at once. Null without WebGL. */
export function probeRenderer(doc: Document = document): string | null {
  let gl: WebGLRenderingContext | null = null;
  try {
    gl = doc.createElement('canvas').getContext('webgl', { failIfMajorPerformanceCaveat: false });
    if (!gl) return null;
    const unmasked = gl.getExtension('WEBGL_debug_renderer_info') ? gl.getParameter(UNMASKED_RENDERER) : null;
    const renderer = typeof unmasked === 'string' && unmasked ? unmasked : gl.getParameter(gl.RENDERER);
    return typeof renderer === 'string' ? renderer : null;
  } catch (error) {
    console.warn('Could not read the WebGL renderer.', error);
    return null;
  } finally {
    gl?.getExtension('WEBGL_lose_context')?.loseContext();
  }
}

/** Whether this webview renders WebGL in software; sets `html[data-costly-paint]` when it does. */
export function markSoftwareRenderer(root: HTMLElement = document.documentElement): boolean {
  const software = classifyRenderer(probeRenderer(root.ownerDocument)) === 'software';
  if (software) root.toggleAttribute('data-costly-paint', true);
  return software;
}
