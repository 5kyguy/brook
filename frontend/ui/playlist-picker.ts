import * as api from "../api";
import type { Playlist, Track } from "../types";
import { openCreatePlaylistModal } from "./playlists";
import { errorMessage, showToast } from "./dom";
import { closeModal, openModal } from "./modal";
import { renderListState } from "./states";

export interface PlaylistPicker {
  open(track: Track): Promise<void>;
}

/** One picker row. Built with DOM APIs so a playlist name is always text,
 *  never markup. */
function optionButton(label: string, className: string): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = className;
  const text = document.createElement("span");
  text.textContent = label;
  button.appendChild(text);
  return button;
}

export function initPlaylistPicker(onChanged?: () => void): PlaylistPicker {
  const modal = document.getElementById("playlist-select-modal");
  const list = document.getElementById("playlist-select-list");
  const cancelBtn = document.getElementById("playlist-select-cancel");

  if (!modal || !list) {
    return { async open() {} };
  }

  let currentTrack: Track | null = null;

  const close = () => {
    closeModal(modal);
    currentTrack = null;
  };

  cancelBtn?.addEventListener("click", close);
  modal.querySelector(".modal-overlay")?.addEventListener("click", close);

  const addTo = async (playlist: Playlist, button: HTMLButtonElement) => {
    const track = currentTrack;
    if (!track) return;
    button.disabled = true;
    try {
      await api.playlists.addToPlaylist(playlist.id, track.id);
      close();
      onChanged?.();
    } catch (error) {
      showToast(errorMessage(error, "Could not add to playlist."), 5000, "error");
    } finally {
      button.disabled = false;
    }
  };

  const render = async () => {
    let playlists: Playlist[];
    try {
      playlists = (await api.playlists.getPlaylists()).filter((p) => p.kind === "user");
    } catch (error) {
      renderListState(list, { kind: "error", error, fallback: "Could not load your playlists." }, () => {
        void render();
      });
      return;
    }

    const create = optionButton("+ Create New Playlist", "modal-option create-new-option");
    create.dataset.action = "create";
    create.addEventListener("click", () => {
      if (!currentTrack) return;
      const pendingTrackId = currentTrack.id;
      close();
      openCreatePlaylistModal({ pendingTrackId });
    });

    const options = playlists.map((playlist) => {
      const option = optionButton(playlist.name, "modal-option");
      option.dataset.id = playlist.id;
      option.addEventListener("click", () => {
        void addTo(playlist, option);
      });
      return option;
    });

    list.replaceChildren(create, ...options);
  };

  return {
    async open(track) {
      currentTrack = track;
      await render();
      openModal(modal);
    },
  };
}
