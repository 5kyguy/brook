import type { Track } from "../types";
import { escapeHtml, formatDuration, isActivationKey, trackArtist, trackLabel } from "../ui/dom";
import { closeModal, openModal } from "../ui/modal";

export interface QueuePanelController {
  refresh(): void;
  open(): void;
  close(): void;
}

export interface QueuePanelDeps {
  getTracks: () => Track[];
  getPlayingTrackId: () => string | null;
  onJump: (trackId: string) => void;
  onRemove: (trackId: string) => void;
  onClear: () => void;
  onReorder: (fromIndex: number, toIndex: number) => void;
}


export function initQueuePanel(deps: QueuePanelDeps): QueuePanelController {
  const overlay = document.getElementById("queue-modal-overlay");
  const listEl = document.getElementById("queue-list");
  const queueBtn = document.getElementById("queue-btn");
  const closeBtn = document.getElementById("close-queue-btn");
  const clearBtn = document.getElementById("clear-queue-btn");

  if (!overlay || !listEl) {
    throw new Error("Missing queue modal elements");
  }

  let draggedIndex: number | null = null;
  let dragArmed = false;

  const open = () => {
    refresh();
    openModal(overlay, { activeClass: "open", initialFocus: closeBtn });
  };

  const close = () => {
    closeModal(overlay, "open");
  };

  const wireDragReorder = () => {
    listEl.querySelectorAll<HTMLElement>(".queue-track-item").forEach((row) => {
      const handle = row.querySelector<HTMLElement>(".drag-handle");
      if (!handle) return;

      handle.addEventListener("mousedown", (event) => {
        event.stopPropagation();
        dragArmed = true;
        row.draggable = true;
      });

      row.addEventListener("dragstart", (event) => {
        if (!dragArmed) {
          event.preventDefault();
          return;
        }
        draggedIndex = Number(row.dataset.queueIndex);
        row.classList.add("dragging");
        if (event.dataTransfer) {
          event.dataTransfer.effectAllowed = "move";
          event.dataTransfer.setData("text/plain", String(draggedIndex));
        }
      });

      row.addEventListener("dragend", () => {
        dragArmed = false;
        row.draggable = false;
        row.classList.remove("dragging");
        draggedIndex = null;
        listEl.querySelectorAll(".queue-track-item").forEach((item) => {
          item.classList.remove("drag-over");
        });
      });

      row.addEventListener("dragover", (event) => {
        if (draggedIndex === null) return;
        event.preventDefault();
        row.classList.add("drag-over");
      });

      row.addEventListener("dragleave", () => {
        row.classList.remove("drag-over");
      });

      row.addEventListener("drop", (event) => {
        event.preventDefault();
        event.stopPropagation();
        row.classList.remove("drag-over");
        const fromIndex = draggedIndex;
        const toIndex = Number(row.dataset.queueIndex);
        if (fromIndex === null || Number.isNaN(toIndex) || fromIndex === toIndex) return;
        deps.onReorder(fromIndex, toIndex);
      });
    });
  };

  const render = () => {
    const tracks = deps.getTracks();
    const playingId = deps.getPlayingTrackId();

    if (tracks.length === 0) {
      listEl.innerHTML =
        '<p class="placeholder-text">Queue is empty. Play a track or add one from the library.</p>';
      return;
    }

    listEl.innerHTML = tracks
      .map((track, index) => {
        const isPlaying = playingId === track.id;
        const title = escapeHtml(trackLabel(track));
        const artist = escapeHtml(trackArtist(track));
        const duration =
          track.durationSecs != null ? formatDuration(track.durationSecs) : "--:--";
        return `
          <div class="queue-track-item${isPlaying ? " playing" : ""}"
               data-track-id="${escapeHtml(track.id)}"
               data-queue-index="${index}"
               role="listitem"
               tabindex="0"
               aria-label="Play ${title} by ${artist}${isPlaying ? " (now playing)" : ""}"
               ${isPlaying ? 'aria-current="true"' : ""}>
            <span class="drag-handle" aria-hidden="true" title="Drag to reorder">
              <use svg="!lucide/grip-vertical.svg" size="16" />
            </span>
            <div class="track-item-details">
              <div class="title">${title}</div>
              <div class="artist">${artist}</div>
            </div>
            <span class="duration">${duration}</span>
            <button type="button" class="queue-remove-btn" title="Remove from queue" aria-label="Remove ${title} from queue" data-remove-id="${escapeHtml(track.id)}">
              <use svg="!lucide/x.svg" size="20" />
            </button>
          </div>
        `;
      })
      .join("");

    listEl.setAttribute("role", "list");
    listEl.querySelectorAll<HTMLElement>(".queue-track-item").forEach((row) => {
      row.addEventListener("keydown", (event) => {
        if (event.target !== row || !isActivationKey(event)) return;
        event.preventDefault();
        const trackId = row.dataset.trackId;
        if (!trackId) return;
        deps.onJump(trackId);
        close();
      });
      row.addEventListener("click", (event) => {
        if ((event.target as HTMLElement).closest(".queue-remove-btn")) return;
        if ((event.target as HTMLElement).closest(".drag-handle")) return;
        if (dragArmed) return;
        const trackId = row.dataset.trackId;
        if (!trackId) return;
        deps.onJump(trackId);
        close();
      });
    });

    listEl.querySelectorAll<HTMLButtonElement>(".queue-remove-btn").forEach((btn) => {
      btn.addEventListener("click", (event) => {
        event.stopPropagation();
        const trackId = btn.dataset.removeId;
        if (!trackId) return;
        deps.onRemove(trackId);
        refresh();
      });
    });

    wireDragReorder();
  };

  const refresh = () => {
    render();
  };

  queueBtn?.addEventListener("click", (event) => {
    event.stopPropagation();
    open();
  });

  closeBtn?.addEventListener("click", (event) => {
    event.stopPropagation();
    close();
  });

  clearBtn?.addEventListener("click", (event) => {
    event.stopPropagation();
    deps.onClear();
    refresh();
  });

  overlay.addEventListener("click", (event) => {
    if (event.target === overlay) close();
  });

  return { refresh, open, close };
}
