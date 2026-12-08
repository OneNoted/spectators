// Small signs for what would otherwise be words: drawn here, sixteen units square, in the text's
// own colour. And pictures of the game's items, which are not drawn here and not shipped: a site
// that has them says where (`[map] items`).

const PATHS: Record<string, string> = {
  dig: "M3 13 9.500 6.500M7 3c3-.800 5.200.200 6.500 2.500M9.500 3.500l3 3",
  place: "M3 6.500 8 4l5 2.500v5L8 14l-5-2.500zM3 6.500 8 9l5-2.500M8 9v5M12 1.500v3M10.500 3h3",
  walk: "M8.500 3.200a1.200 1.200 0 1 0 0-.010M8 5.500 6.500 9l2 2 .500 3.500M6.500 9 5 13.500M7.500 6.500 10.500 8l1.500 1.500M7.500 6.500 5 8",
  eat: "M5 2v4a1.500 1.500 0 0 0 3 0V2M6.500 2v12M11 14V2c-1.500 1-2 2.500-2 5h2",
  fight: "M13.500 2.500 6 10M13.500 2.500h-3M13.500 2.500v3M4 8l4 4M3 13l2-2M2.500 13.500l1-1",
  store: "M2.500 6.500h11v6.500h-11zM2.500 6.500 4 3.500h8l1.500 3M7 9h2",
  craft: "M2.500 2.500h11v11h-11zM6.200 2.500v11M9.800 2.500v11M2.500 6.200h11M2.500 9.800h11",
  wait: "M8 2.500a5.500 5.500 0 1 0 .010 0M8 5v3l2 1.500",
  left: "M2.500 12.500h11M4 12.500V8M8 12.500V4M12 12.500V9.500",
  pace: "M2.500 11.500a5.500 5.500 0 1 1 11 0M8 11.500 10.500 7",
  scan: "M2.500 5V2.500H5M11 2.500h2.500V5M13.500 11v2.500H11M5 13.500H2.500V11M5 8h6",
  hand: "M5 8V4a1 1 0 0 1 2 0v3M7 7V3a1 1 0 0 1 2 0v4M9 7V4a1 1 0 0 1 2 0v5.500c0 2.500-1.500 4-3.500 4S4.500 12 4 10.500L3 8a1 1 0 0 1 2-.500",
  dot: "M8 6.500a1.500 1.500 0 1 0 .010 0",
};
export type IconName = keyof typeof PATHS;

/** A sign by name; an unknown name is a dot, so a file may name signs a later page knows. */
export function icon(name: string | undefined): HTMLElement {
  const i = document.createElement("i");
  i.className = "sign";
  i.setAttribute("aria-hidden", "true");
  i.innerHTML = `<svg viewBox="0 0 16 16"><path d="${PATHS[name ?? ""] ?? PATHS.dot}"/></svg>`;
  return i;
}

let itemsFrom: string | null = null;
/** Where pictures of the game's items are, with `{name}` where the item's name goes, or nowhere. */
export function useItems(template: string | null | undefined): void {
  itemsFrom = template?.includes("{name}") ? template : null;
}
export const plain = (item: string): string => item.replace(/^minecraft:/, "").replace(/_/g, " ");
/** An item as its picture, with its name for whoever can't see it; nothing when the site has no
 * pictures, and gone again when it has none of this one. */
export function itemPicture(item: string): HTMLImageElement | null {
  const name = item.replace(/^minecraft:/, "");
  if (!itemsFrom || !/^[a-z0-9_]+$/.test(name)) return null;
  const img = document.createElement("img");
  img.className = "item";
  img.alt = "";
  img.title = plain(name);
  img.loading = "lazy";
  img.decoding = "async";
  [img.width, img.height] = [20, 20];
  img.src = itemsFrom.replace("{name}", name);
  img.onerror = () => img.remove();
  return img;
}
