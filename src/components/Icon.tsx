import type { ToolCategory } from "../types";

type IconName =
  | ToolCategory
  | "spark"
  | "folder"
  | "openFolder"
  | "play"
  | "settings"
  | "check"
  | "copy"
  | "send"
  | "attach"
  | "close"
  | "plus"
  | "chevronLeft"
  | "chevronRight"
  | "terminal";

const paths: Record<IconName, string> = {
  video:
    "M5 7.5A2.5 2.5 0 0 1 7.5 5h9A2.5 2.5 0 0 1 19 7.5v9a2.5 2.5 0 0 1-2.5 2.5h-9A2.5 2.5 0 0 1 5 16.5v-9Zm6.2 2.1 4 2.4-4 2.4V9.6Z",
  image:
    "M4.5 7A2.5 2.5 0 0 1 7 4.5h10A2.5 2.5 0 0 1 19.5 7v10a2.5 2.5 0 0 1-2.5 2.5H7A2.5 2.5 0 0 1 4.5 17V7Zm2 8.4 3.2-3.2a1.1 1.1 0 0 1 1.6 0l1 1 2.2-2.6a1.1 1.1 0 0 1 1.7 0l1.3 1.6M8.8 8.8h.01",
  document:
    "M7 4.5A2.5 2.5 0 0 1 9.5 2h4.8L19 6.7v10.8a2.5 2.5 0 0 1-2.5 2.5h-7A2.5 2.5 0 0 1 7 17.5v-13Zm7-2v4.7h4.7M10 11h5M10 14h5M10 17h3",
  archive:
    "m12 3.5 7.5 4v9L12 20.5l-7.5-4v-9l7.5-4Zm0 8.2 7.1-3.8M12 11.7 4.9 7.9M12 11.7v8.3",
  spark:
    "m12 3 1.7 5.3L19 10l-5.3 1.7L12 17l-1.7-5.3L5 10l5.3-1.7L12 3Zm6.2 11.5.6 1.7 1.7.6-1.7.6-.6 1.7-.6-1.7-1.7-.6 1.7-.6.6-1.7Z",
  folder:
    "M4 8.5A2.5 2.5 0 0 1 6.5 6h3.2l1.7 1.8h6.1A2.5 2.5 0 0 1 20 10.3v5.2a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 15.5v-7Z",
  openFolder:
    "M4 8.5A2.5 2.5 0 0 1 6.5 6h3.2l1.7 1.8h6.1A2.5 2.5 0 0 1 20 10.3v1.2h-6.2a2 2 0 0 0-1.8 1.1L9.4 18H6.5A2.5 2.5 0 0 1 4 15.5v-7Zm6.8 9.5 2.7-5.3h7L18 18h-7.2Z",
  play:
    "M8.5 5.5v13l10-6.5-10-6.5Z",
  settings:
    "M12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7Zm7.5 3.5c0 .45-.04.88-.12 1.3l1.62 1.25-1.8 3.1-1.9-.78a7.5 7.5 0 0 1-2.2 1.28L14.8 20h-3.6l-.3-1.85a7.5 7.5 0 0 1-2.2-1.28l-1.9.78-1.8-3.1 1.62-1.25A7 7 0 0 1 6.5 12c0-.45.04-.88.12-1.3L5 9.45l1.8-3.1 1.9.78a7.5 7.5 0 0 1 2.2-1.28L11.2 4h3.6l.3 1.85a7.5 7.5 0 0 1 2.2 1.28l1.9-.78 1.8 3.1-1.62 1.25c.08.42.12.85.12 1.3Z",
  check:
    "M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17Zm4 6.7-5 5-2.6-2.6",
  copy:
    "M9 3.5h7.5a2 2 0 0 1 2 2V16M6.5 7h7a2 2 0 0 1 2 2v9.5a2 2 0 0 1-2 2h-7a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2Z",
  send:
    "M4 4 20 12 4 20l3-8-3-8Zm3 8h13",
  attach:
    "M9 14.5 14.5 9a3 3 0 0 1 4.2 4.2l-7 7a4.5 4.2 0 0 1-6.4-6.4l8-8a6 6 0 0 1 8.5 8.5L13 22",
  close:
    "M6 6l12 12M18 6 6 18",
  plus:
    "M12 5v14M5 12h14",
  chevronLeft:
    "M15 18 9 12l6-6",
  chevronRight:
    "M9 6l6 6-6 6",
  terminal:
    "M5 7.5 9 12l-4 4.5M14.5 16.5H19",
};

type IconProps = {
  name: IconName;
};

export function Icon({ name }: IconProps) {
  return (
    <svg
      className="icon"
      viewBox="0 0 24 24"
      aria-hidden="true"
      fill="none"
      stroke="currentColor"
      strokeLinecap="round"
      strokeLinejoin="round"
      strokeWidth="2"
    >
      <path d={paths[name]} />
    </svg>
  );
}
