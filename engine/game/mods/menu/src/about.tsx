// The About page, a page of the menu mod's own (the Debug tab's last line opens it).

import { Note, Section } from "claysong/ui/kit";
import type { SettingsHostUpscaler } from "claysong/settings-host";
import { t } from "claysong/i18n";
import { CREDITS, MARKS } from "./credits.ts";

/** The About page's id. */
export const ABOUT = "@about";

/** About: the version is the banner's; the third-party parts Claysong ships, each with its licence, and the vendor's mark
 *  of the upscaler in use (NVIDIA DLSS, AMD FSR, Intel XeSS), only while it is. */
export function AboutPage({ upscaler }: { upscaler: SettingsHostUpscaler | null }) {
  return (
    <>
      {MARKS.filter((m) => m.upscaler === upscaler).map((m) => (
        <Section key={m.upscaler} title={t("Upscaler")}>
          <Note>{m.line}</Note>
        </Section>
      ))}
      <Section title={t("Credits")}>
        <Note tone="muted">{t("Claysong is built with these, each under its own licence:")}</Note>
        {CREDITS.map((c) => (
          <Note key={c.folder}>{`${c.name}: ${c.licence}. ${c.url}`}</Note>
        ))}
      </Section>
    </>
  );
}
