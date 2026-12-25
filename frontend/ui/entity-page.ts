import * as api from "../api";
import type { Track } from "../types";
import { isActivationKey } from "./dom";
import { renderListState } from "./states";
import { renderTrackList, type TrackListActions } from "./track-list";

export interface EntityPageController {
  openArtist(name: string): Promise<void>;
  openAlbum(name: string): Promise<void>;
  refresh(): Promise<void>;
}

export function initEntityPages(
  actions: TrackListActions,
  getPlayingTrackId: () => string | null,
): EntityPageController {
  const artistContainer = document.getElementById("artist-tracks-container");
  const albumContainer = document.getElementById("album-tracks-container");
  const artistTitle = document.getElementById("entity-artist-title");
  const albumTitle = document.getElementById("entity-album-title");
  let artistName = "";
  let albumName = "";

  const renderArtist = (tracks: Track[]) => {
    if (artistTitle) artistTitle.textContent = artistName;
    if (!artistContainer) return;
    renderTrackList(artistContainer, tracks, {
      ...actions,
      playingTrackId: getPlayingTrackId(),
      emptyMessage: "No tracks for this artist.",
    });
  };

  const renderAlbum = (tracks: Track[]) => {
    if (albumTitle) albumTitle.textContent = albumName;
    if (!albumContainer) return;
    renderTrackList(albumContainer, tracks, {
      ...actions,
      playingTrackId: getPlayingTrackId(),
      emptyMessage: "No tracks for this album.",
    });
  };

  return {
    async openArtist(name) {
      artistName = name;
      try {
        renderArtist(await api.library.getTracks({ artist: name, sortBy: "album" }));
      } catch (error) {
        if (artistTitle) artistTitle.textContent = name;
        if (artistContainer) {
          renderListState(
            artistContainer,
            { kind: "error", error, fallback: "Could not load this artist." },
            () => void this.openArtist(name),
          );
        }
      }
    },
    async openAlbum(name) {
      albumName = name;
      try {
        renderAlbum(await api.library.getTracks({ album: name, sortBy: "title" }));
      } catch (error) {
        if (albumTitle) albumTitle.textContent = name;
        if (albumContainer) {
          renderListState(
            albumContainer,
            { kind: "error", error, fallback: "Could not load this album." },
            () => void this.openAlbum(name),
          );
        }
      }
    },
    async refresh() {
      if (artistName) await this.openArtist(artistName);
      if (albumName) await this.openAlbum(albumName);
    },
  };
}

export function initTrackContextMenu(handlers: {
  onGoToArtist: (name: string) => void;
  onGoToAlbum: (name: string) => void;
  onAddToPlaylist: (track: Track) => void;
  onPlayNext: (track: Track) => void;
  onAddToQueue: (track: Track) => void;
}): void {
  const menu = document.getElementById("context-menu");
  if (!menu) return;

  let targetTrack: Track | null = null;
  let returnFocus: HTMLElement | null = null;
  const items = () => Array.from(menu.querySelectorAll<HTMLElement>("li[data-action]"));
  const isOpen = () => menu.style.display === "block";

  const close = (restoreFocus: boolean) => {
    if (!isOpen()) return;
    menu.style.display = "none";
    if (restoreFocus && returnFocus?.isConnected) returnFocus.focus();
    returnFocus = null;
  };

  const focusItem = (index: number) => {
    const list = items();
    if (list.length === 0) return;
    const next = (index + list.length) % list.length;
    list.forEach((item, i) => {
      item.tabIndex = i === next ? 0 : -1;
    });
    list[next].focus();
  };

  document.addEventListener("contextmenu", (event) => {
    const row = (event.target as HTMLElement).closest<HTMLElement>(".track-item[data-track-id]");
    if (!row) return;
    event.preventDefault();
    const trackId = row.dataset.trackId;
    if (!trackId) return;
    // The context-menu key and Shift+F10 report no pointer position; anchor
    // the menu to the focused row instead.
    const fromKeyboard = event.clientX === 0 && event.clientY === 0;
    const rect = row.getBoundingClientRect();
    const x = fromKeyboard ? rect.left + 24 : event.clientX;
    const y = fromKeyboard ? rect.bottom : event.clientY;

    void api.library.getTrack(trackId).then((track) => {
      targetTrack = track;
      returnFocus = row;
      menu.style.display = "block";
      menu.style.left = `${x}px`;
      menu.style.top = `${y}px`;
      focusItem(0);
    });
  });

  document.addEventListener("click", () => {
    close(false);
  });

  const activate = (item: HTMLElement) => {
    if (!targetTrack) return;
    const action = item.dataset.action;
    if (action === "play-next") {
      handlers.onPlayNext(targetTrack);
    } else if (action === "add-to-queue") {
      handlers.onAddToQueue(targetTrack);
    } else if (action === "go-to-artist" && targetTrack.artist) {
      handlers.onGoToArtist(targetTrack.artist);
    } else if (action === "go-to-album" && targetTrack.album) {
      handlers.onGoToAlbum(targetTrack.album);
    } else if (action === "add-to-playlist") {
      handlers.onAddToPlaylist(targetTrack);
    }
  };

  items().forEach((item) => {
    item.addEventListener("click", (event) => {
      event.stopPropagation();
      // Add to playlist opens a dialog that takes focus itself.
      close(item.dataset.action !== "add-to-playlist");
      activate(item);
    });
  });

  menu.addEventListener("keydown", (event) => {
    const list = items();
    const current = list.indexOf(document.activeElement as HTMLElement);
    switch (event.key) {
      case "ArrowDown":
        event.preventDefault();
        focusItem(current + 1);
        break;
      case "ArrowUp":
        event.preventDefault();
        focusItem(current - 1);
        break;
      case "Home":
        event.preventDefault();
        focusItem(0);
        break;
      case "End":
        event.preventDefault();
        focusItem(list.length - 1);
        break;
      case "Escape":
        event.preventDefault();
        event.stopPropagation();
        close(true);
        break;
      case "Tab":
        close(false);
        break;
      default:
        if (isActivationKey(event) && current >= 0) {
          event.preventDefault();
          list[current].click();
        }
    }
  });
}
