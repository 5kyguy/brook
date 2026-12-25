import type { PlaybackState, RepeatMode, Track } from "../types";
import { formatDuration, trackLabel, trackSubtitle } from "../ui/dom";
import { setCoverImage } from "../ui/cover-art";
import { SVG_HEART, SVG_HEART_FILLED, SVG_PAUSE, SVG_PLAY } from "../ui/icons";
import { setVolumeButtonMuted } from "../ui/shell";
import * as api from "../api";
import { bindDragSlider, setSliderAria } from "./slider";

export interface PlayerBar {
  sync(state: PlaybackState): void;
  setTrack(track: Track | null): void;
  setProgress(positionSecs: number, durationSecs: number): void;
  syncQueueControls(shuffle: boolean, repeat: RepeatMode): void;
}

export interface PlayerBarOptions {
  onPrev?: () => void | Promise<void>;
  onNext?: () => void | Promise<void>;
  onToggleShuffle?: () => boolean | Promise<boolean>;
  onCycleRepeat?: () => RepeatMode | Promise<RepeatMode>;
  onToggleFavorite?: () => void | Promise<void>;
  onAddToPlaylist?: () => void | Promise<void>;
  onToggleMute?: () => void | Promise<void>;
}

const PLACEHOLDER_TITLE = "Nothing playing";
const PLACEHOLDER_ARTIST = "Pick a track from your library";

/** "1:23 of 4:56" for a seek slider. */
export function seekValueText(position: number, duration: number): string {
  return `${formatDuration(position)} of ${formatDuration(duration)}`;
}

export const REPEAT_LABELS: Record<RepeatMode, string> = {
  off: "Repeat: off",
  all: "Repeat: all",
  one: "Repeat: one track",
};

export function syncShuffleButton(button: HTMLElement | null, shuffle: boolean): void {
  if (!button) return;
  button.classList.toggle("active", shuffle);
  button.setAttribute("aria-pressed", shuffle ? "true" : "false");
}

/** Repeat has three states, so the label names the mode; `aria-pressed`
 *  says whether any repeat is on, and the "1" badge marks repeat-one. */
export function syncRepeatButton(button: HTMLElement | null, repeat: RepeatMode): void {
  if (!button) return;
  button.classList.toggle("active", repeat !== "off");
  button.classList.toggle("repeat-one", repeat === "one");
  button.setAttribute("aria-pressed", repeat === "off" ? "false" : "true");
  button.setAttribute("aria-label", REPEAT_LABELS[repeat]);
  button.title = REPEAT_LABELS[repeat];
}

export function initPlayerBar(options: PlayerBarOptions = {}): PlayerBar {
  const titleEl = document.querySelector<HTMLElement>(".now-playing-bar .details .title");
  const albumEl = document.querySelector<HTMLElement>(".now-playing-bar .details .album");
  const artistEl = document.querySelector<HTMLElement>(".now-playing-bar .details .artist");
  const playBtn = document.querySelector<HTMLButtonElement>(".now-playing-bar .play-pause-btn");
  const shuffleBtn = document.getElementById("shuffle-btn");
  const prevBtn = document.getElementById("prev-btn");
  const nextBtn = document.getElementById("next-btn");
  const repeatBtn = document.getElementById("repeat-btn");
  const likeBtn = document.getElementById("now-playing-like-btn");
  const addPlaylistBtn = document.getElementById("now-playing-add-playlist-btn");
  const mobileAddPlaylistBtn = document.getElementById("mobile-add-playlist-btn");
  const currentTimeEl = document.getElementById("current-time");
  const totalTimeEl = document.getElementById("total-duration");
  const progressBar = document.getElementById("progress-bar");
  const progressFill = document.getElementById("progress-fill");
  const volumeBar = document.getElementById("volume-bar");
  const volumeFill = document.getElementById("volume-fill");
  const volumeBtn = document.getElementById("volume-btn");
  const coverEl = document.querySelector<HTMLImageElement>(".now-playing-bar .cover");
  const fullscreenBtn = document.getElementById("open-fullscreen-btn") as HTMLButtonElement | null;

  let currentTrack: Track | null = null;
  let playbackStatus: PlaybackState["status"] = "stopped";
  let durationSecs = 0;
  let positionSecs = 0;
  let volume = 1;
  let scrubbing = false;

  const updatePlayButton = () => {
    if (!playBtn) return;
    const playing = playbackStatus === "playing";
    playBtn.innerHTML = playing ? SVG_PAUSE(20) : SVG_PLAY(20);
    playBtn.title = playing ? "Pause" : "Play";
    playBtn.setAttribute("aria-label", playBtn.title);
  };

  const updateLikeButton = (track: Track | null) => {
    if (!likeBtn) return;
    const liked = Boolean(track?.isFavorite);
    likeBtn.classList.toggle("active", liked);
    likeBtn.innerHTML = liked ? SVG_HEART_FILLED(20) : SVG_HEART(20);
    likeBtn.title = liked ? "Remove from Favorites" : "Save to Favorites";
    likeBtn.setAttribute("aria-label", likeBtn.title);
    likeBtn.setAttribute("aria-pressed", liked ? "true" : "false");
  };

  const syncQueueControls = (shuffle: boolean, repeat: RepeatMode) => {
    syncShuffleButton(shuffleBtn, shuffle);
    syncRepeatButton(repeatBtn, repeat);
  };

  const setVolumeUi = (level: number) => {
    const pct = level * 100;
    if (volumeFill) {
      volumeFill.style.setProperty("--volume-level", `${pct}%`);
      volumeFill.style.width = `${pct}%`;
    }
    setVolumeButtonMuted(false, level);
    if (volumeBar) setSliderAria(volumeBar, level, 1, `${Math.round(pct)}%`);
  };

  const setProgressUi = (position: number, duration: number) => {
    const bounded = duration > 0 ? Math.min(duration, Math.max(0, position)) : 0;
    if (currentTimeEl) currentTimeEl.textContent = formatDuration(bounded);
    if (totalTimeEl) totalTimeEl.textContent = formatDuration(duration);
    if (progressFill) {
      const ratio = duration > 0 ? bounded / duration : 0;
      progressFill.style.width = `${ratio * 100}%`;
    }
    if (progressBar) setSliderAria(progressBar, bounded, duration, seekValueText(bounded, duration));
  };

  playBtn?.addEventListener("click", () => {
    if (!currentTrack) return;
    void (async () => {
      if (playbackStatus === "playing") {
        await api.playback.pause();
      } else if (playbackStatus === "paused") {
        await api.playback.resume();
      } else {
        await api.playback.playCurrent();
      }
    })();
  });

  shuffleBtn?.addEventListener("click", () => {
    void Promise.resolve(options.onToggleShuffle?.()).then((shuffle) => {
      if (typeof shuffle === "boolean") syncShuffleButton(shuffleBtn, shuffle);
    });
  });

  prevBtn?.addEventListener("click", () => {
    void options.onPrev?.();
  });

  nextBtn?.addEventListener("click", () => {
    void options.onNext?.();
  });

  repeatBtn?.addEventListener("click", () => {
    void Promise.resolve(options.onCycleRepeat?.()).then((repeat) => {
      if (repeat) {
        syncQueueControls(shuffleBtn?.classList.contains("active") ?? false, repeat);
      }
    });
  });

  likeBtn?.addEventListener("click", () => {
    if (!currentTrack) return;
    void options.onToggleFavorite?.();
  });

  const openAddToPlaylist = () => {
    if (!currentTrack) return;
    void options.onAddToPlaylist?.();
  };
  addPlaylistBtn?.addEventListener("click", openAddToPlaylist);
  mobileAddPlaylistBtn?.addEventListener("click", openAddToPlaylist);

  updateLikeButton(null);
  updatePlayButton();
  syncQueueControls(false, "off");

  if (progressBar) {
    bindDragSlider(progressBar, {
      getMax: () => durationSecs,
      canInteract: () => durationSecs > 0,
      onDragStart: () => {
        scrubbing = true;
      },
      onDragEnd: () => {
        scrubbing = false;
      },
      onPreview: (value) => {
        setProgressUi(value, durationSecs);
      },
      onSeek: (value) => {
        void api.playback.seek(value);
      },
      keyboard: {
        label: "Seek",
        step: 5,
        bigStep: 30,
        getValue: () => positionSecs,
      },
    });
  }

  if (volumeBar) {
    bindDragSlider(volumeBar, {
      getMax: () => 1,
      seekOnMove: true,
      onPreview: (value) => {
        volume = value;
        setVolumeUi(value);
      },
      onSeek: (value) => {
        volume = value;
        void api.playback.setVolume(value);
        setVolumeUi(value);
      },
      keyboard: {
        label: "Volume",
        step: 0.05,
        bigStep: 0.2,
        getValue: () => volume,
      },
    });
  }

  volumeBtn?.addEventListener("click", () => {
    void options.onToggleMute?.();
  });

  return {
    sync(state) {
      playbackStatus = state.status;
      durationSecs = state.durationSecs;
      volume = state.volume;
      if (!scrubbing) positionSecs = state.positionSecs;
      updatePlayButton();
      setVolumeUi(state.volume);
      this.setProgress(state.positionSecs, state.durationSecs);
    },
    setTrack(track) {
      currentTrack = track;
      updateLikeButton(track);
      if (!titleEl || !artistEl || !albumEl) return;
      if (!track) {
        titleEl.textContent = PLACEHOLDER_TITLE;
        albumEl.textContent = "";
        artistEl.textContent = PLACEHOLDER_ARTIST;
        if (coverEl) setCoverImage(coverEl, null);
        if (fullscreenBtn) fullscreenBtn.disabled = true;
        return;
      }
      titleEl.textContent = trackLabel(track);
      albumEl.textContent = track.album ?? "";
      artistEl.textContent = track.artist ?? trackSubtitle(track);
      if (coverEl) setCoverImage(coverEl, track.id);
      if (fullscreenBtn) fullscreenBtn.disabled = false;
    },
    setProgress(position, duration) {
      durationSecs = duration;
      if (!scrubbing) positionSecs = position;
      if (!scrubbing) setProgressUi(position, duration);
    },
    syncQueueControls,
  };
}
