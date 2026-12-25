import * as api from "../api";
import type { Track } from "../types";
import { renderListState } from "./states";
import { renderTrackList } from "./track-list";

export interface RecentPage {
  refresh(): Promise<void>;
}

export function initRecentPage(
  onPlay: (track: Track, queue?: Track[]) => void,
  onToggleFavorite: (track: Track) => void,
  onAddToPlaylist: (track: Track) => void,
  getPlayingTrackId: () => string | null,
): RecentPage {
  const container = document.getElementById("recent-tracks-container");
  if (!container) {
    throw new Error("Missing recent-tracks-container");
  }
  const listEl = container;

  async function refresh() {
    let tracks: Track[];
    try {
      tracks = await api.stats.getRecentTracks(50);
    } catch (error) {
      renderListState(
        listEl,
        { kind: "error", error, fallback: "Could not load recently played tracks." },
        () => void refresh(),
      );
      return;
    }
    renderTrackList(listEl, tracks, {
      onPlay,
      onToggleFavorite,
      onAddToPlaylist,
      playingTrackId: getPlayingTrackId(),
      showInlineLike: true,
      emptyMessage: "Nothing played yet. Start a track from your library.",
    });
  }

  return { refresh };
}
