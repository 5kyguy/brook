import * as api from "../api";
import { BlobUrlLru } from "./blob-url-cache";

export const COVER_PLACEHOLDER = "./assets/appicon.png";

/** Which cover variant to resolve for a given track. Lists use the small
 *  thumbnail (one IPC round-trip, tiny payload); the player and detail
 *  headers use the full image. */
export type CoverVariant = "thumb" | "full";

/** Most recent covers kept as object URLs. Older ones are revoked once no
 *  `<img>` shows them, so a long session does not pin every cover it ever
 *  showed. Thumbs are ~5 KB each; full covers can be hundreds of KB, so far
 *  fewer of those stay. */
export const COVER_CACHE_LIMITS: Record<CoverVariant, number> = {
  thumb: 600,
  full: 24,
};

/** True while an `<img>` in the document still shows `url`. An evicted
 *  cover that is still on screen (player bar, fullscreen, a detail header,
 *  a row) is kept until a later sweep finds it unused. */
function isShownInDocument(url: string): boolean {
  if (typeof document === "undefined") return false;
  const quoted = url.replace(/["\\]/g, "\\$&");
  return document.querySelector(`img[src="${quoted}"]`) !== null;
}

function makeCoverCache(variant: CoverVariant): BlobUrlLru {
  return new BlobUrlLru(
    COVER_CACHE_LIMITS[variant],
    (url) => URL.revokeObjectURL(url),
    isShownInDocument,
  );
}

// Separate URL caches per variant so a list thumb and a player full do not
// clobber each other for the same track.
const coverUrlCache = new Map<CoverVariant, BlobUrlLru>([
  ["thumb", makeCoverCache("thumb")],
  ["full", makeCoverCache("full")],
]);

/** One fetch per (variant, track) at a time, shared by single lookups and
 *  list batches, so two callers never mint two object URLs for the same
 *  cover and revoke the one the other already showed. */
const coverRequests = new Map<string, Promise<string>>();

function requestKey(variant: CoverVariant, trackId: string): string {
  return `${variant}:${trackId}`;
}

/** Cache fetched art for `trackId`. If another request cached a cover while
 *  this one was waiting, that URL wins and no second object URL is made. */
function storeCover(
  cache: BlobUrlLru,
  trackId: string,
  art: api.library.AlbumArtPayload | null | undefined,
): string {
  const existing = cache.get(trackId);
  if (existing) return existing;
  if (!art?.data?.length) {
    cache.set(trackId, COVER_PLACEHOLDER);
    return COVER_PLACEHOLDER;
  }
  const blob = new Blob([art.data], { type: art.mimeType });
  const url = URL.createObjectURL(blob);
  cache.set(trackId, url);
  return url;
}

const MAX_CONCURRENT_COVERS = 6;
let coversInFlight = 0;
const coverQueue: Array<() => void> = [];

function runCoverQueue(): void {
  while (coversInFlight < MAX_CONCURRENT_COVERS && coverQueue.length > 0) {
    const next = coverQueue.shift();
    if (!next) break;
    coversInFlight += 1;
    next();
  }
}

function scheduleCoverTask(task: () => Promise<void>): void {
  const run = () => {
    void task().finally(() => {
      coversInFlight -= 1;
      runCoverQueue();
    });
  };

  if (coversInFlight < MAX_CONCURRENT_COVERS) {
    coversInFlight += 1;
    run();
  } else {
    coverQueue.push(run);
  }
}

export async function getTrackCoverUrl(
  trackId: string,
  variant: CoverVariant = "full",
): Promise<string> {
  const cache = coverUrlCache.get(variant)!;
  const cached = cache.get(trackId);
  if (cached) return cached;

  if (!api.isTauri()) {
    return COVER_PLACEHOLDER;
  }

  const key = requestKey(variant, trackId);
  const inFlight = coverRequests.get(key);
  if (inFlight) return inFlight;

  const request = new Promise<string>((resolve) => {
    scheduleCoverTask(async () => {
      let art: api.library.AlbumArtPayload | null = null;
      try {
        art =
          variant === "thumb"
            ? await api.library.getAlbumArtThumb(trackId)
            : await api.library.getAlbumArt(trackId);
      } catch {
        art = null;
      }
      resolve(storeCover(cache, trackId, art));
    });
  }).finally(() => {
    coverRequests.delete(key);
  });
  coverRequests.set(key, request);
  return request;
}

/** Show `url` on a row image unless the row was recycled for another track
 *  while the cover loaded. */
function showRowCover(img: HTMLImageElement, trackId: string, url: string): void {
  if (img.dataset.trackId === trackId) img.src = url;
}

/** List rows use the small thumbnail, fetched in one batched IPC round-trip
 *  for all visible rows that are not already cached or already loading. */
export function applyTrackCovers(container: HTMLElement): void {
  const imgs = Array.from(
    container.querySelectorAll<HTMLImageElement>(".track-item-cover[data-track-id]"),
  );
  if (imgs.length === 0) return;

  const cache = coverUrlCache.get("thumb")!;
  const need = new Map<string, HTMLImageElement[]>();
  for (const img of imgs) {
    const id = img.dataset.trackId;
    if (!id) continue;
    const cached = cache.get(id);
    if (cached) {
      img.src = cached;
      continue;
    }
    // A single lookup or an earlier batch is already fetching this cover:
    // wait for its URL instead of minting a rival one.
    const inFlight = coverRequests.get(requestKey("thumb", id));
    if (inFlight) {
      void inFlight.then((url) => showRowCover(img, id, url));
      continue;
    }
    const rows = need.get(id);
    if (rows) rows.push(img);
    else need.set(id, [img]);
  }
  if (need.size === 0) return;

  // Several rows can share an album cover, so fetch each id once.
  const uniqueIds = Array.from(need.keys());
  const settle = new Map<string, (url: string) => void>();
  for (const id of uniqueIds) {
    const key = requestKey("thumb", id);
    const request = new Promise<string>((resolve) => settle.set(id, resolve)).finally(() => {
      coverRequests.delete(key);
    });
    coverRequests.set(key, request);
  }

  scheduleCoverTask(async () => {
    let byId = new Map<string, api.library.AlbumArtPayload | null>();
    try {
      const items = await api.library.getAlbumArtBatch(uniqueIds);
      byId = new Map(items.map((i) => [i.id, i.art]));
    } catch {
      // Every id falls back to the placeholder below.
    }
    for (const [id, rows] of need) {
      const url = storeCover(cache, id, byId.get(id));
      for (const img of rows) showRowCover(img, id, url);
      settle.get(id)?.(url);
    }
  });
}

/** Player / now-playing uses the full image. A slower fetch for an older
 *  track must not replace the cover after the track has already changed. */
export function setCoverImage(img: HTMLImageElement | null, trackId: string | null): void {
  if (!img) return;
  const token = trackId ?? "";
  img.dataset.coverTrack = token;
  if (!trackId) {
    img.src = COVER_PLACEHOLDER;
    return;
  }
  void getTrackCoverUrl(trackId, "full").then((url) => {
    if (img.dataset.coverTrack !== token) return;
    img.src = url;
  });
}

export async function fillCoverCollage(
  container: HTMLElement,
  trackIds: string[],
  variant: CoverVariant = "full",
): Promise<void> {
  container.replaceChildren();
  const ids = trackIds.slice(0, 4);
  if (ids.length === 0) return;

  const urls = await Promise.all(ids.map((id) => getTrackCoverUrl(id, variant)));
  const isDetailCollage = container.classList.contains("detail-header-collage");

  if (ids.length === 1) {
    const img = document.createElement("img");
    img.src = urls[0] ?? COVER_PLACEHOLDER;
    img.alt = "";
    container.appendChild(img);
    return;
  }

  if (!isDetailCollage) {
    container.classList.add("card-collage", `items-${ids.length}`);
  }

  urls.forEach((url, index) => {
    const img = document.createElement("img");
    img.src = url;
    img.alt = "";
    if (ids.length === 3 && index === 0) {
      img.style.gridRow = "span 2";
    }
    container.appendChild(img);
  });
}

export async function applyPlaylistCardCover(
  card: HTMLElement,
  trackIds: string[],
): Promise<void> {
  const wrapper = card.querySelector<HTMLElement>(".card-image-wrapper");
  if (!wrapper) return;

  wrapper.querySelector(".card-collage")?.remove();
  const img = wrapper.querySelector<HTMLImageElement>(".card-image");

  if (trackIds.length === 0) {
    if (img) img.src = COVER_PLACEHOLDER;
    return;
  }

  if (trackIds.length === 1 && img) {
    img.style.display = "";
    void getTrackCoverUrl(trackIds[0], "thumb").then((url) => {
      img.src = url;
    });
    return;
  }

  if (img) img.style.display = "none";
  const collage = document.createElement("div");
  collage.className = "card-collage";
  wrapper.appendChild(collage);
  await fillCoverCollage(collage, trackIds, "thumb");
}

export async function applyPlaylistDetailArtwork(
  imageEl: HTMLImageElement | null,
  collageEl: HTMLElement | null,
  trackIds: string[],
): Promise<void> {
  if (!imageEl || !collageEl) return;

  collageEl.className = "detail-header-collage";
  collageEl.replaceChildren();

  if (trackIds.length === 0) {
    imageEl.style.display = "";
    collageEl.style.display = "none";
    imageEl.src = COVER_PLACEHOLDER;
    return;
  }

  if (trackIds.length === 1) {
    collageEl.style.display = "none";
    imageEl.style.display = "";
    setCoverImage(imageEl, trackIds[0]);
    return;
  }

  imageEl.style.display = "none";
  collageEl.style.display = "";
  await fillCoverCollage(collageEl, trackIds);
}
