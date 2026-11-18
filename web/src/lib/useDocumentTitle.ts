import { useEffect } from "react";
import { pageTitle } from "./pageTitle";

/** Writes the tab title of the page that calls it, from `pageTitle`. */
export function useDocumentTitle(parts: Array<string | null | undefined>) {
  const title = pageTitle(parts);
  useEffect(() => {
    document.title = title;
  }, [title]);
}
