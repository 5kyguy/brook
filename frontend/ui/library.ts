import * as api from "../api";
import { DevTimer, devLog } from "../api/dev-log";
import type { Track } from "../types";
import { applyTrackCovers, COVER_PLACEHOLDER } from "./cover-art";
import { filterStateToQuery, initFilterBar, type FilterBar } from "./filters";
import { escapeHtml, isActivationKey, trackArtist, trackLabel } from "./dom";
import { renderListState } from "./states";
import { renderTrackList } from "./track-list";
import { VirtualTrackList } from "./virtual-list";
import { wireInPageSearch } from "./search";
import { SVG_HEART, SVG_HEART_FILLED } from "./icons";

export interface LibraryPage {
  refresh(): Promise<void>;
  refreshFacets(): Promise<void>;
  refreshLiked(): Promise<void>;
  refreshLocalTracks(): Promise<void>;
  setScanStatus(message: string): void;
  /** Show a scan failure with a Retry button. */
  setScanError(message: string, code?: string): void;
  setScanInFlight(inFlight: boolean): void;
  getPlayingTrackId(): string | null;
  setPlayingTrackId(id: string | null): void;
  closeLocalPanel(): void;
}

const LIKED_VIEW_KEY = "brook-liked-view";

function setLocalPanelOpen(open: boolean): void {
  const panel = document.getElementById("library-local-panel");
  const main = document.getElementById("library-main-sections");
  const openBtn = document.getElementById("library-open-local-btn");
  if (!panel || !main) return;

  panel.hidden = !open;
  panel.classList.toggle("open", open);
  main.hidden = open;
  openBtn?.setAttribute("aria-expanded", open ? "true" : "false");
  document.getElementById("page-library")?.classList.toggle("library-local-open", open);
}


function renderLikedGrid(
  container: HTMLElement,
  tracks: Track[],
  options: {
    onPlay: (track: Track, queue?: Track[]) => void;
    onToggleFavorite: (track: Track) => void;
    playingTrackId: string | null;
    emptyMessage?: string;
  },
): void {
  if (tracks.length === 0) {
    renderListState(container, { kind: "empty", message: options.emptyMessage ?? "No liked tracks yet." });
    return;
  }

  container.innerHTML = `<div class="library-liked-grid" role="list">${tracks
    .map((track) => {
      const isPlaying = options.playingTrackId === track.id;
      const title = escapeHtml(trackLabel(track));
      const artist = escapeHtml(trackArtist(track));
      return `
        <div class="library-liked-grid-item${isPlaying ? " playing" : ""}" data-track-id="${escapeHtml(track.id)}" role="listitem" tabindex="0" aria-label="Play ${title} by ${artist}">
          <img class="library-liked-grid-cover" data-track-id="${escapeHtml(track.id)}" src="${COVER_PLACEHOLDER}" alt="" loading="lazy" />
          <button type="button" class="library-liked-grid-like like-btn${track.isFavorite ? " active" : ""}" title="${track.isFavorite ? "Remove from Favorites" : "Save to Favorites"}" aria-label="${track.isFavorite ? "Remove" : "Save"} ${title} ${track.isFavorite ? "from" : "to"} Favorites" aria-pressed="${track.isFavorite ? "true" : "false"}">
            ${track.isFavorite ? SVG_HEART_FILLED(18) : SVG_HEART(18)}
          </button>
          <div class="library-liked-grid-meta">
            <div class="title">${title}</div>
            <div class="artist">${artist}</div>
          </div>
        </div>
      `;
    })
    .join("")}</div>`;

  applyTrackCovers(container);

  container.querySelectorAll<HTMLElement>(".library-liked-grid-item").forEach((item) => {
    const trackId = item.dataset.trackId;
    const track = tracks.find((t) => t.id === trackId);
    if (!track) return;

    item.addEventListener("click", (event) => {
      if ((event.target as HTMLElement).closest(".library-liked-grid-like")) return;
      options.onPlay(track, tracks);
    });

    item.addEventListener("keydown", (event) => {
      if (event.target !== item || !isActivationKey(event)) return;
      event.preventDefault();
      options.onPlay(track, tracks);
    });

    item.querySelector(".library-liked-grid-like")?.addEventListener("click", (event) => {
      event.stopPropagation();
      options.onToggleFavorite(track);
    });
  });
}

export function initLibraryPage(
  onPlay: (track: Track, queue?: Track[]) => void,
  onToggleFavorite: (track: Track) => void,
  onAddToPlaylist: (track: Track) => void,
): LibraryPage {
  const statusEl = document.getElementById("library-scan-status");
  const retryBtn = document.getElementById("library-scan-retry") as HTMLButtonElement | null;
  const markMissingBtn = document.getElementById(
    "library-scan-mark-missing",
  ) as HTMLButtonElement | null;
  const likedContainer = document.getElementById("library-tracks-container");
  const localListEl = document.getElementById("local-files-list");
  const filtersMount = document.getElementById("library-filters");
  const likedToolbar = document.getElementById("library-liked-tracks-toolbar");
  const openLocalBtn = document.getElementById("library-open-local-btn");
  const closeLocalBtn = document.getElementById("library-close-local-btn");
  const likedListBtn = document.getElementById("library-liked-tracks-view-list");
  const likedGridBtn = document.getElementById("library-liked-tracks-view-grid");

  if (!likedContainer || !localListEl) {
    throw new Error("Missing library containers");
  }

  let likedTracks: Track[] = [];
  let playingTrackId: string | null = null;
  let libraryHasTracks = false;
  let localPanelOpen = false;
  let scanInFlight = false;
  let markMissingArmed = false;
  // The local panel uses a viewport recycler: only the visible rows are in
  // the DOM, and track data is fetched on demand in pages from the backend.
  let virtualList: VirtualTrackList | null = null;
  let likedView: "list" | "grid" =
    localStorage.getItem(LIKED_VIEW_KEY) === "grid" ? "grid" : "list";
  const filterBar: FilterBar | null = filtersMount ? initFilterBar(filtersMount) : null;

  const listOptions = (tracks: Track[]) => ({
    onPlay,
    onToggleFavorite,
    onAddToPlaylist,
    playingTrackId,
    showInlineLike: true,
  });

  const syncLikedViewButtons = () => {
    likedListBtn?.classList.toggle("active", likedView === "list");
    likedGridBtn?.classList.toggle("active", likedView === "grid");
    likedListBtn?.setAttribute("aria-pressed", likedView === "list" ? "true" : "false");
    likedGridBtn?.setAttribute("aria-pressed", likedView === "grid" ? "true" : "false");
    likedContainer.classList.toggle("grid-view", likedView === "grid");
  };

  const renderLiked = () => {
    if (likedTracks.length > 0 && likedToolbar) {
      likedToolbar.style.display = "flex";
    } else if (likedToolbar) {
      likedToolbar.style.display = "none";
    }
    syncLikedViewButtons();

    if (likedView === "grid") {
      renderLikedGrid(likedContainer, likedTracks, {
        onPlay,
        onToggleFavorite,
        playingTrackId,
      });
      return;
    }

    renderTrackList(likedContainer, likedTracks, {
      ...listOptions(likedTracks),
      emptyMessage: "No liked tracks yet.",
    });
  };

  likedListBtn?.addEventListener("click", () => {
    likedView = "list";
    localStorage.setItem(LIKED_VIEW_KEY, "list");
    renderLiked();
  });

  likedGridBtn?.addEventListener("click", () => {
    likedView = "grid";
    localStorage.setItem(LIKED_VIEW_KEY, "grid");
    renderLiked();
  });

  const localScrollRoot = (): HTMLElement | null => localListEl.parentElement;

  const buildVirtualList = (): VirtualTrackList => {
    const root = localScrollRoot();
    const list = new VirtualTrackList(root ?? localListEl, localListEl!, {
      onPlay,
      onToggleFavorite,
      onAddToPlaylist,
      showInlineLike: true,
      noMatchMessage: "No tracks match these filters.",
      getPlayingTrackId: () => playingTrackId,
      getFilter: () =>
        filterBar ? filterStateToQuery(filterBar.getState()) : undefined,
      emptyMessage: "No tracks found in your music folder.",
    });
    list.attach();
    return list;
  };

  async function refreshLocalOnly() {
    const fetchStart = performance.now();
    if (!virtualList) virtualList = buildVirtualList();
    await virtualList.reset();
    devLog(
      "boot",
      `local virtual list reset: ${virtualList.count} total (${Math.round(performance.now() - fetchStart)}ms)`,
    );
  }

  if (filterBar) {
    filterBar.onChange(() => {
      if (localPanelOpen) void virtualList?.reset();
    });
  }

  wireInPageSearch(
    "library-liked-tracks-search",
    () => likedTracks,
    (filtered) => {
      if (likedView === "grid") {
        renderLikedGrid(likedContainer, filtered, {
          onPlay,
          onToggleFavorite,
          playingTrackId,
          emptyMessage: "No liked tracks matched your search.",
        });
        return;
      }
      renderTrackList(likedContainer, filtered, {
        ...listOptions(filtered),
        emptyMessage: "No liked tracks matched your search.",
      });
    },
  );

  openLocalBtn?.addEventListener("click", () => {
    setLocalPanelOpen(true);
    localPanelOpen = true;
    void refreshLocalOnly();
  });
  closeLocalBtn?.addEventListener("click", () => {
    setLocalPanelOpen(false);
    localPanelOpen = false;
    virtualList?.detach();
  });

  const page: LibraryPage = {
    getPlayingTrackId: () => playingTrackId,
    setPlayingTrackId(id) {
      playingTrackId = id;
      virtualList?.invalidate();
    },
    async refresh() {
      await Promise.all([
        this.refreshLiked(),
        localPanelOpen ? refreshLocalOnly() : Promise.resolve(),
      ]);
    },
    async refreshLiked() {
      try {
        likedTracks = await api.library.getFavorites();
      } catch (error) {
        renderListState(
          likedContainer,
          { kind: "error", error, fallback: "Could not load your favorites." },
          () => void this.refreshLiked(),
        );
        return;
      }
      renderLiked();
    },
    async refreshLocalTracks() {
      if (!localPanelOpen) return;
      await refreshLocalOnly();
    },
    async refreshFacets() {
      const facetsStart = performance.now();
      const facets = await api.library.getLibraryFacets();
      devLog(
        "boot",
        `getLibraryFacets: ${facets.trackCount} tracks (${Math.round(performance.now() - facetsStart)}ms)`,
      );
      libraryHasTracks = facets.trackCount > 0;
      filterBar?.setFacets(facets);
      if (filtersMount) {
        filtersMount.hidden = !libraryHasTracks;
      }
    },
    setScanStatus(message: string) {
      if (statusEl) {
        statusEl.textContent = message;
        statusEl.classList.remove("is-error");
      }
      if (retryBtn) retryBtn.hidden = true;
      if (markMissingBtn) {
        markMissingBtn.hidden = true;
        markMissingBtn.textContent = "Mark missing anyway";
      }
      markMissingArmed = false;
    },
    setScanError(message: string, code?: string) {
      scanInFlight = false;
      if (statusEl) {
        statusEl.textContent = message;
        statusEl.classList.add("is-error");
      }
      if (retryBtn) {
        retryBtn.hidden = false;
        retryBtn.disabled = false;
      }
      if (markMissingBtn) {
        const largeDrop = code === "large_drop";
        markMissingBtn.hidden = !largeDrop;
        markMissingBtn.disabled = false;
        markMissingBtn.textContent = "Mark missing anyway";
      }
      markMissingArmed = false;
    },
    closeLocalPanel() {
      setLocalPanelOpen(false);
      localPanelOpen = false;
    },
    setScanInFlight(inFlight: boolean) {
      scanInFlight = inFlight;
      if (retryBtn) retryBtn.disabled = inFlight;
      if (markMissingBtn) markMissingBtn.disabled = inFlight;
    },
  };

  retryBtn?.addEventListener("click", () => {
    if (scanInFlight) return;
    startBackgroundLibraryScan(page);
  });

  markMissingBtn?.addEventListener("click", () => {
    if (scanInFlight) return;
    if (!markMissingArmed) {
      markMissingArmed = true;
      markMissingBtn.textContent = "Confirm mark missing";
      return;
    }
    startBackgroundLibraryScan(page, { allowLargeDrop: true });
  });

  return page;
}

/** Fast boot path: facets + liked only (no full local track list). */
export async function loadCachedLibrary(page: LibraryPage): Promise<void> {
  const timer = new DevTimer("boot", "loadCachedLibrary");
  await page.refreshFacets();
  timer.step("refreshFacets");
  await page.refreshLiked();
  timer.step("refreshLiked");
  timer.finish("ok");
}

/**
 * Start a background scan. Completion is handled by the `library:scan-complete`
 * listener; failures and a silent backend end in an error state with Retry so
 * the status never stays on "Scanning…".
 */
export function startBackgroundLibraryScan(
  page: LibraryPage,
  options?: { allowLargeDrop?: boolean },
): void {
  page.setScanInFlight(true);
  page.setScanStatus("Scanning music library…");
  void api.library
    .scanLibrary(options)
    .catch((error: unknown) => {
      const message = error instanceof Error ? error.message : "Library scan failed.";
      const code =
        error instanceof Error && "code" in error && typeof error.code === "string"
          ? error.code
          : undefined;
      devLog("scan", `background scan failed: ${message}`);
      page.setScanError(message, code);
    })
    .finally(() => {
      page.setScanInFlight(false);
    });
}
