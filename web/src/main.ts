// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Entry point of the UI bundle: htmx 4 with the hx-csp extension, plus the
// small modules every page needs. Pages work without this script; it only
// enhances them.
import "htmx.org";
import "htmx.org/dist/ext/hx-csp.js";
import { installCsrf } from "./csrf";
import { installA11ySwaps } from "./a11y";
import { installErrorToasts, installToastButtons } from "./toast";
import { installTheme } from "./theme";
import { installMenus } from "./menu";
import { installSidebar } from "./sidebar";
import { installPasskeys } from "./passkeys";
import { installEditors } from "./editor";
import { installSuggestions } from "./suggest";
import { installPlaceSuggestions } from "./places";
import { installBriefImages } from "./briefimages";
import { installNamesFields } from "./names";
import { installFieldHelpers } from "./fields";
import { installCopyButtons } from "./copy";
import { installChoices } from "./choice";
import { installNavigation } from "./nav";
import { installReplies } from "./replies";
import { installCloseButtons } from "./disclosure";
import { installTooltips } from "./tooltip";
import { installHunkNavigation } from "./hunknav";
import { installExpansion } from "./expand";
import { installChangeKeys } from "./changekeys";
import { installDocView } from "./docview";
import { installDiagrams } from "./diagram";
import { installFindFile } from "./findfile";
import { installFindKey } from "./findkey";
import { installDialogs } from "./dialog";
import { installShortcutList } from "./shortcuts";
import { installGoTo } from "./goto";
import { installBusy } from "./busy";
import { installPalette } from "./palette";
import { installZoneProposal } from "./timezone";
import { installElapsedTimes } from "./elapsed";
import { installUploads } from "./uploads";

installCsrf();
installA11ySwaps();
installErrorToasts();
installToastButtons();
installTheme();
installMenus();
installSidebar();
installReplies();
installCloseButtons();
installTooltips();
installHunkNavigation();
installExpansion();
installChangeKeys();
installGoTo();
installUploads();
installBusy();
installFindKey();
installFindFile();
installDocView();
installDiagrams();
installDialogs();
installShortcutList();
installPalette();
installZoneProposal();
installElapsedTimes();
installPasskeys();
installEditors();
installNamesFields();
installSuggestions();
installPlaceSuggestions();
installBriefImages();
installFieldHelpers();
installCopyButtons();
installChoices();
installNavigation();
