import * as api from "../api";
import type { Playlist, PlaylistKind, Track } from "../types";
import { applyPlaylistCardCover, applyPlaylistDetailArtwork } from "./cover-art";
import { errorMessage, escapeHtml, makeActivatable, runWithErrorToast, showToast } from "./dom";
import { closeModal, openModal } from "./modal";
import { renderListState } from "./states";
import { SVG_LIST_MUSIC } from "./icons";
import { renderTrackList } from "./track-list";
import { wireInPageSearch } from "./search";
import { openSmartPlaylistEditorFor, openSmartPlaylistModal, wireSmartPlaylistModal } from "./smart-playlist";
import type { Router } from "./router";


function chartDescription(kind: PlaylistKind): string {
  switch (kind) {
    case "weeklyTop":
      return "Your most played tracks this week.";
    case "monthlyTop":
      return "Your most played tracks this month.";
    case "quarterlyTop":
      return "Your most played tracks this quarter.";
    case "yearlyTop":
      return "Your most played tracks this year.";
    default:
      return "";
  }
}

function createUserPlaylistCardHTML(playlist: Playlist): string {
  const count = playlist.trackCount;
  const chartClass = playlist.kind !== "user" && playlist.kind !== "smart" ? " chart-playlist" : "";
  const smartBadge =
    playlist.kind === "smart"
      ? `<span class="card-badge smart-playlist-badge">smart</span>`
      : "";
  return `
    <div class="card user-playlist${chartClass}" data-user-playlist-id="${escapeHtml(playlist.id)}" data-href="/userplaylist/${escapeHtml(playlist.id)}" style="cursor: pointer;">
      <div class="card-image-wrapper">
        <img src="./assets/appicon.png" alt="" class="card-image" loading="lazy" />
        ${smartBadge}
      </div>
      <div class="card-info">
        <h3 class="card-title">${escapeHtml(playlist.name)}</h3>
        <p class="card-subtitle">${count} track${count === 1 ? "" : "s"}</p>
      </div>
    </div>
  `;
}

async function decoratePlaylistCard(card: HTMLElement, playlistId: string): Promise<void> {
  try {
    const tracks = await api.playlists.getPlaylistTracks(playlistId);
    await applyPlaylistCardCover(
      card,
      tracks.slice(0, 4).map((track) => track.id),
    );
  } catch {
    /* keep placeholder */
  }
}

export interface PlaylistsController {
  refresh(): Promise<void>;
  openPlaylist(id: string): Promise<void>;
}

export function initPlaylists(
  router: Router,
  onPlay: (track: Track, queue?: Track[]) => void,
  onToggleFavorite: (track: Track) => void,
  onAddToPlaylist: (track: Track) => void,
  getPlayingTrackId: () => string | null,
): PlaylistsController {
  const grid = document.getElementById("my-playlists-container");
  const chartGrid = document.getElementById("chart-playlists-container");
  const createCard = document.getElementById("library-create-playlist-card");
  const createSmartCard = document.getElementById("library-create-smart-playlist-card");
  const detailTitle = document.getElementById("playlist-detail-title");
  const detailMeta = document.getElementById("playlist-detail-meta");
  const detailDescription = document.getElementById("playlist-detail-description");
  const detailImage = document.getElementById("playlist-detail-image") as HTMLImageElement | null;
  const detailCollage = document.getElementById("playlist-detail-collage");
  const detailList = document.getElementById("playlist-detail-tracklist");
  const playPlaylistBtn = document.getElementById("play-playlist-btn");
  const detailActions = document.querySelector("#page-playlist .detail-header-actions");

  if (!grid || !createCard || !detailTitle || !detailMeta || !detailList) {
    throw new Error("Missing playlist elements");
  }

  const playlistGrid = grid;
  const titleEl = detailTitle;
  const metaEl = detailMeta;
  const tracksList = detailList;

  let playlists: Playlist[] = [];
  let currentPlaylistId: string | null = null;
  let currentPlaylistKind: PlaylistKind = "user";
  let currentPlaylistTracks: Track[] = [];

  wireInPageSearch(
    "track-list-search-input",
    () => currentPlaylistTracks,
    (filtered) => {
      renderTrackList(tracksList, filtered, {
        onPlay,
        onToggleFavorite,
        onAddToPlaylist,
        playingTrackId: getPlayingTrackId(),
        showInlineLike: true,
        showRemoveAction: currentPlaylistKind === "user",
        onRemoveFromPlaylist: currentPlaylistId
          ? (track) => {
              const id = currentPlaylistId!;
              void runWithErrorToast(async () => {
                await api.playlists.removeFromPlaylist(id, track.id);
                await openPlaylist(id);
              }, "Could not remove the track from this playlist.");
            }
          : undefined,
        // Nothing left after filtering a non-empty playlist means the search matched nothing.
        emptyMessage:
          currentPlaylistTracks.length > 0
            ? "No tracks match your search."
            : "This playlist is empty.",
      });
    },
  );

  createCard.addEventListener("click", () => {
    openCreatePlaylistModal({ openAfterCreate: true });
  });

  createSmartCard?.addEventListener("click", () => {
    openSmartPlaylistModal({ openAfterSave: true });
  });

  wireSmartPlaylistModal(async (result) => {
    await refresh();
    await openPlaylist(result.playlistId);
  });

  playPlaylistBtn?.addEventListener("click", () => {
    if (currentPlaylistTracks.length === 0) return;
    onPlay(currentPlaylistTracks[0], currentPlaylistTracks);
  });

  function ensurePlaylistAdminButtons(isChart: boolean): void {
    document.getElementById("playlist-rename-btn")?.remove();
    document.getElementById("playlist-delete-btn")?.remove();
    document.getElementById("playlist-edit-rules-btn")?.remove();
    if (isChart || !detailActions || !currentPlaylistId) return;

    const playlist = playlists.find((p) => p.id === currentPlaylistId);
    const isSmart = playlist?.kind === "smart";

    const renameBtn = document.createElement("button");
    renameBtn.id = "playlist-rename-btn";
    renameBtn.type = "button";
    renameBtn.className = "btn-secondary";
    renameBtn.textContent = "Rename";
    renameBtn.addEventListener("click", () => {
      const nextName = window.prompt("Rename playlist", playlist?.name ?? "");
      if (!nextName?.trim() || !currentPlaylistId) return;
      const id = currentPlaylistId;
      void runWithErrorToast(async () => {
        await api.playlists.updatePlaylist(id, nextName.trim());
        await refresh();
        await openPlaylist(id);
      }, "Could not rename the playlist.");
    });

    const deleteBtn = document.createElement("button");
    deleteBtn.id = "playlist-delete-btn";
    deleteBtn.type = "button";
    deleteBtn.className = "btn-secondary delete-playlist-btn";
    deleteBtn.textContent = "Delete";
    deleteBtn.addEventListener("click", () => {
      if (!currentPlaylistId) return;
      if (!window.confirm(`Delete playlist "${playlist?.name ?? "this playlist"}"?`)) return;
      const id = currentPlaylistId;
      void runWithErrorToast(async () => {
        await api.playlists.deletePlaylist(id);
        currentPlaylistId = null;
        await refresh();
        router.navigate("library");
      }, "Could not delete the playlist.");
    });

    detailActions.appendChild(renameBtn);

    if (isSmart && currentPlaylistId) {
      const editRulesBtn = document.createElement("button");
      editRulesBtn.id = "playlist-edit-rules-btn";
      editRulesBtn.type = "button";
      editRulesBtn.className = "btn-secondary";
      editRulesBtn.textContent = "Edit rules";
      editRulesBtn.addEventListener("click", () => {
        if (!currentPlaylistId) return;
        void openSmartPlaylistEditorFor(
          currentPlaylistId,
          playlist?.name ?? "",
          true,
        ).then(() => {
          // Re-open the playlist after the editor saves (wireSmartPlaylistModal
          // already navigates; this refreshes the list underneath).
          void refresh();
        });
      });
      detailActions.appendChild(editRulesBtn);
    }

    detailActions.appendChild(deleteBtn);
  }

  async function refresh() {
    playlists = await api.playlists.getPlaylists();
    const charts = playlists.filter((p) => p.kind !== "user" && p.kind !== "smart");
    const userPlaylists = playlists.filter((p) => p.kind === "user" || p.kind === "smart");

    if (chartGrid) {
      chartGrid.replaceChildren();
      for (const playlist of charts) {
        const wrapper = document.createElement("div");
        wrapper.innerHTML = createUserPlaylistCardHTML(playlist);
        const card = wrapper.firstElementChild as HTMLElement;
        card.addEventListener("click", () => {
          router.openPlaylist(playlist.id);
        });
        makeActivatable(card, () => router.openPlaylist(playlist.id), { role: "link" });
        chartGrid.appendChild(card);
        void decoratePlaylistCard(card, playlist.id);
      }
      chartGrid.parentElement?.classList.toggle("hidden-section", charts.length === 0);
    }

    playlistGrid.querySelectorAll(".user-playlist").forEach((el) => el.remove());
    for (const playlist of userPlaylists) {
      const wrapper = document.createElement("div");
      wrapper.innerHTML = createUserPlaylistCardHTML(playlist);
      const card = wrapper.firstElementChild as HTMLElement;
      card.addEventListener("click", () => {
        router.openPlaylist(playlist.id);
      });
      makeActivatable(card, () => router.openPlaylist(playlist.id), { role: "link" });
      playlistGrid.insertBefore(card, createCard);
      void decoratePlaylistCard(card, playlist.id);
    }
  }

  async function openPlaylist(id: string) {
    currentPlaylistId = id;
    const playlist = playlists.find((p) => p.id === id);
    currentPlaylistKind = playlist?.kind ?? "user";
    const isChart = currentPlaylistKind !== "user" && currentPlaylistKind !== "smart";
    const isSmart = currentPlaylistKind === "smart";
    let tracks: Track[];
    try {
      tracks = await api.playlists.getPlaylistTracks(id);
    } catch (error) {
      titleEl.textContent = playlist?.name ?? "Playlist";
      metaEl.textContent = "";
      currentPlaylistTracks = [];
      renderListState(
        tracksList,
        { kind: "error", error, fallback: "Could not load this playlist." },
        () => void openPlaylist(id),
      );
      return;
    }
    currentPlaylistTracks = tracks;
    titleEl.textContent = playlist?.name ?? "Playlist";
    metaEl.textContent = isChart
      ? `${tracks.length} tracks · auto-updated`
      : `${tracks.length} tracks`;

    if (detailDescription) {
      if (isChart) {
        detailDescription.textContent = chartDescription(currentPlaylistKind);
        detailDescription.style.display = detailDescription.textContent ? "" : "none";
      } else {
        detailDescription.textContent = "";
        detailDescription.style.display = "none";
      }
    }

    await applyPlaylistDetailArtwork(
      detailImage,
      detailCollage,
      tracks.slice(0, 4).map((track) => track.id),
    );
    ensurePlaylistAdminButtons(isChart);

    const isUser = currentPlaylistKind === "user";
    renderTrackList(tracksList, tracks, {
      onPlay,
      onToggleFavorite,
      onAddToPlaylist,
      playingTrackId: getPlayingTrackId(),
      showInlineLike: true,
      showRemoveAction: isUser,
      onRemoveFromPlaylist: isUser
        ? (track) => {
            void runWithErrorToast(async () => {
              await api.playlists.removeFromPlaylist(id, track.id);
              await openPlaylist(id);
            }, "Could not remove the track from this playlist.");
          }
        : undefined,
      emptyMessage: isSmart
        ? "No tracks match these rules."
        : "This playlist is empty.",
    });
  }

  return { refresh, openPlaylist };
}

export interface OpenCreatePlaylistModalOptions {
  /** Add this track to the new playlist after creation (from add-to-playlist flow). */
  pendingTrackId?: string;
  /** Navigate to the new playlist detail view after creation (library create card). */
  openAfterCreate?: boolean;
}

export interface PlaylistModalSaveResult {
  playlist: Playlist;
  pendingTrackId?: string;
  openAfterCreate: boolean;
}

export function openCreatePlaylistModal(options: OpenCreatePlaylistModalOptions = {}): void {
  const modal = document.getElementById("playlist-modal");
  const nameInput = document.getElementById("playlist-name-input") as HTMLInputElement | null;
  if (!modal || !nameInput) return;

  delete modal.dataset.pendingTrackId;
  delete modal.dataset.openAfterCreate;
  if (options.pendingTrackId) modal.dataset.pendingTrackId = options.pendingTrackId;
  if (options.openAfterCreate) modal.dataset.openAfterCreate = "true";

  nameInput.value = "";
  openModal(modal, { initialFocus: nameInput });
}

export function wirePlaylistModalSave(
  onSaved: (result: PlaylistModalSaveResult) => void,
): void {
  const modal = document.getElementById("playlist-modal");
  const saveBtn = document.getElementById("playlist-modal-save");
  const cancelBtn = document.getElementById("playlist-modal-cancel");
  const nameInput = document.getElementById("playlist-name-input") as HTMLInputElement | null;

  if (!modal || !saveBtn || !nameInput) return;

  let saving = false;

  const close = () => {
    closeModal(modal);
    delete modal.dataset.pendingTrackId;
    delete modal.dataset.openAfterCreate;
  };

  const submit = () => {
    if (saving) return;
    const name = nameInput.value.trim();
    if (!name) {
      nameInput.focus();
      return;
    }
    const pendingTrackId = modal.dataset.pendingTrackId;
    const openAfterCreate = modal.dataset.openAfterCreate === "true";
    saving = true;
    saveBtn.setAttribute("disabled", "true");
    void (async () => {
      try {
        const playlist = await api.playlists.createPlaylist(name);
        close();
        onSaved({
          playlist,
          pendingTrackId,
          openAfterCreate,
        });
      } catch (error) {
        console.error(error);
        showToast(errorMessage(error, "Could not create the playlist."), 5000, "error");
      } finally {
        saving = false;
        saveBtn.removeAttribute("disabled");
      }
    })();
  };

  cancelBtn?.addEventListener("click", close);
  modal.querySelector(".modal-overlay")?.addEventListener("click", close);

  saveBtn.addEventListener("click", submit);

  nameInput.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      submit();
    } else if (event.key === "Escape") {
      event.preventDefault();
      close();
    }
  });
}

export function ensureCreatePlaylistCardArt(): void {
  const art = document.querySelector("#library-create-playlist-card .library-create-dashed-art");
  if (art && !art.innerHTML.trim()) {
    art.innerHTML = SVG_LIST_MUSIC(28);
  }
}
