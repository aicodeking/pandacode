import { parseAttachments } from './message-attachments';
import type { Message } from './types';

/** What the sent-image cache needs from the workspace (src/main.ts). */
export interface SentImageDeps {
  /** `prompt_image`: the image's data URL, or null when it has expired. */
  read(id: string): Promise<string | null>;
  /** The context blocks a user message carries after its typed text. */
  contextBlocks(content: string): { blocks: string[] };
  /** A new image arrived: transcript markup that shows it must redraw. */
  loaded(): void;
}

export interface SentImageCache {
  /** Loaded data URLs, newest last (an LRU bounded by count and size). */
  readonly images: Map<string, string>;
  cache(id: string, url: string): void;
  messageImageIds(messages: readonly Message[]): string[];
  read(id: string): Promise<string | null>;
  load(id: string): void;
}

// Sent images live in the capture registry for a week. Only loaded data URLs occupy the LRU; pending reads share a promise.
const SENT_IMAGE_LIMIT = 16, SENT_IMAGE_CHARS = 8 * 1024 * 1024;

const sentImageSelector = (id: string): string => `img[data-prompt-image="${typeof CSS !== 'undefined' && CSS.escape ? CSS.escape(id) : id.replace(/["\\]/g, '\\$&')}"]`;

function paintSentImage(id: string, url: string): void {
  for (const img of document.querySelectorAll<HTMLImageElement>(`${sentImageSelector(id)}[hidden]`)) {
    img.src = url; img.hidden = false;
    if (img.nextElementSibling?.matches('svg.icon')) img.nextElementSibling.remove();
  }
}

export function createSentImageCache(deps: SentImageDeps): SentImageCache {
  const sentImages = new Map<string, string>();
  const pendingSentImages = new Map<string, Promise<string | null>>();
  function cacheSentImage(id: string, url: string): void {
    sentImages.delete(id); sentImages.set(id, url);
    let chars = 0; for (const value of sentImages.values()) chars += value.length;
    for (const [key, value] of sentImages) {
      if (sentImages.size <= SENT_IMAGE_LIMIT && chars <= SENT_IMAGE_CHARS) break;
      if (key === id) continue;
      sentImages.delete(key); chars -= value.length;
    }
  }
  /** Image ids the given messages attach, so deleting their thread can drop them from the cache. */
  function messageImageIds(messages: readonly Message[]): string[] {
    return messages.filter(m => m.role === 'user').flatMap(m => parseAttachments(deps.contextBlocks(m.content).blocks))
      .flatMap(item => item.kind === 'image' && item.imageId ? [item.imageId] : []);
  }
  function readSentImage(id: string): Promise<string | null> {
    const pending = pendingSentImages.get(id);
    if (pending) return pending;
    const read = deps.read(id).then(url => {
      if (!url?.startsWith('data:image/')) return null;
      cacheSentImage(id, url);
      deps.loaded();
      paintSentImage(id, url);
      return url;
    }).catch(() => null).finally(() => pendingSentImages.delete(id));
    pendingSentImages.set(id, read);
    return read;
  }
  function loadSentImage(id: string): void {
    const cached = sentImages.get(id);
    if (cached) { cacheSentImage(id, cached); return; }
    // The old row (including one just reattached by drawTranscript) can carry an evicted image. Copy it into any
    // replacement chip once the synchronous redraw has finished, without promoting it into the LRU.
    const mounted = document.querySelector<HTMLImageElement>(`${sentImageSelector(id)}[src^="data:image/"]`)?.src;
    if (mounted) { queueMicrotask(() => paintSentImage(id, mounted)); return; }
    void readSentImage(id);
  }
  return { images: sentImages, cache: cacheSentImage, messageImageIds, read: readSentImage, load: loadSentImage };
}
