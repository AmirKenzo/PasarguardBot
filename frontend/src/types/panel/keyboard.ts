/** Mirrors crates/api/src/models/panel/keyboard.rs */
import type { PanelAuthRequest, PanelEnvelope } from "./common";

/** "none" clears the built-in default colour; an empty value keeps it. */
export interface PanelKeyboardButton {
  key: string;
  section: string;
  title?: string | null;
  default_text?: string | null;
  text?: string | null;
  /** English label; the packaged one is used while it is empty. */
  default_text_en?: string | null;
  text_en?: string | null;
  style?: string | null;
  /** Colour the bot uses while `style` is unset (null). */
  default_style?: string | null;
  default_icon?: string | null;
  icon?: string | null;
  hidden: boolean;
  in_home: boolean;
  /** Empty when the button can render; otherwise why the bot holds it back. */
  blocked: string;
}

export interface PanelKeyboardResponse extends PanelEnvelope {
  layout: string[][];
  buttons: PanelKeyboardButton[];
  home_keys: string[];
  sections: string[];
  style_options: string[];
  premium_emoji_enabled: boolean;
}

/** Rows of button keys, top to bottom. Empty rows are dropped. */
export interface PanelKeyboardLayoutRequest extends PanelAuthRequest {
  layout: string[][];
  hidden: string[];
}

export interface PanelKeyboardButtonSaveRequest extends PanelAuthRequest {
  key: string;
  text?: string;
  /** Left out, the stored English label stays as it is. */
  text_en?: string;
  style?: string;
  icon?: string;
}

export interface PanelKeyboardIconClearRequest extends PanelAuthRequest {
  key: string;
}
