import { create } from "zustand";

export interface ConfirmOptions {
  title: string;
  message: string;
  confirmLabel?: string;
  /** Red confirm button for actions that cannot be undone. */
  danger?: boolean;
  /** The user must type this text before confirming. */
  requireText?: string;
}

interface DialogState {
  request: (ConfirmOptions & { resolve: (ok: boolean) => void }) | null;
  close: (ok: boolean) => void;
}

export const useDialogStore = create<DialogState>((set, get) => ({
  request: null,
  close: (ok) => {
    get().request?.resolve(ok);
    set({ request: null });
  },
}));

/**
 * In-app confirmation. Do not use `window.confirm`: the Tauri dialog plugin replaces it with an
 * asynchronous version, so `if (!window.confirm(...))` never stops anything.
 */
export function confirmDialog(options: ConfirmOptions): Promise<boolean> {
  return new Promise((resolve) => {
    useDialogStore.getState().request?.resolve(false);
    useDialogStore.setState({ request: { ...options, resolve } });
  });
}
