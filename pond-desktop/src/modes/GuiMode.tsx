import { useCallback, useState } from "react";
import { ToastContainer } from "../components/Toast";
import { useAppState, useAppDispatch } from "../state/useAppContext";
import type { GuiSection } from "../desktopState";
import type { ScheduleRunNotification } from "../api/types";
import { NotificationsPopover } from "../hub/NotificationsPopover";
import { useBackTarget } from "../hub/state/backTrail";
import { Hub } from "../hub/Hub";
import { HubDrawer, type DrawerNav } from "../hub/HubDrawer";
import { ShellBar } from "../hub/ShellBar";
import { HubOverlay } from "../hub/overlays/HubOverlay";
import { centreUnreadCount } from "../state/householdNotices";

import { Dashboard } from "../sections/Dashboard";
import { Chat } from "../sections/Chat";
import { Saved } from "../sections/Saved";
import { Watches } from "../sections/Watches";
import { MyGoose } from "../sections/MyGoose";
import { Devices } from "../sections/Devices";
import { Mesh } from "../sections/Mesh";
import { Pairing } from "../sections/Pairing";
import { Schedules } from "../sections/Schedules";
import { Context } from "../sections/Context";
import { Skills } from "../sections/Skills";
import { Recipes } from "../sections/Recipes";
import { Models } from "../sections/Models";
import { Prompts } from "../sections/Prompts";
import { SettingsCatalogueView } from "../settings/SettingsCatalogue";
import { Faces } from "../sections/Faces";
import { Household } from "../sections/Household";
import { Canvas } from "../sections/Canvas";
import { Logs } from "../sections/Logs";
import { Extensions } from "../sections/Extensions";
import { Notifications } from "../sections/Notifications";

function SectionContent({ section }: { section: GuiSection }) {
  switch (section) {
    case "dashboard": return <Dashboard />;
    case "chat":      return <Chat />;
    case "saved":     return <Saved />;
    case "watches":   return <Watches />;
    case "mygoose":   return <MyGoose />;
    case "devices":   return <Devices />;
    case "mesh":      return <Mesh />;
    case "pairing":   return <Pairing />;
    case "schedules":     return <Schedules />;
    case "notifications": return <Notifications />;
    case "skills":     return <Skills />;
    case "recipes":    return <Recipes />;
    case "extensions": return <Extensions />;
    case "models":    return <Models />;
    case "prompts":   return <Prompts />;
    case "context":   return <Context />;
    case "settings":  return <SettingsCatalogueView />;
    case "faces":     return <Faces />;
    case "household": return <Household />;
    case "canvas":    return <Canvas />;
    case "logs":      return <Logs />;
    case "hub":       return null; // rendered by GuiMode before this switch
  }
}

export function GuiMode() {
  const state = useAppState();
  const dispatch = useAppDispatch();
  const [menuOpen, setMenuOpen] = useState(false);
  const [bellOpen, setBellOpen] = useState(false);
  const closeBell = useCallback(() => setBellOpen(false), []);
  const backTo = useBackTarget<GuiSection>("giap-back-sections", state.section, "dashboard");

  // As the Notifications section opens a row: a run's "View on Canvas" carries its debrief.
  function openFromNotification(route: string, run?: ScheduleRunNotification) {
    if (route === "canvas" && run) {
      dispatch({ type: "SET_DEBRIEF_CONTEXT", payload: { type: "debrief", run } });
    }
    dispatch({ type: "SET_SECTION", payload: route as GuiSection });
  }

  function navigate(nav: DrawerNav) {
    if (nav.kind === "voice") {
      dispatch({ type: "SET_MODE", payload: "voice" });
      return;
    }
    dispatch({ type: "SET_SECTION", payload: nav.section });
  }

  // Hub mode: the hub shell carries its own copy of the same drawer.
  if (state.section === "hub") {
    return <Hub />;
  }

  return (
    <div className="app-shell">
      <div className="app-main">
        <ShellBar
          onMenu={() => setMenuOpen(true)}
          onBell={() => setBellOpen((o) => !o)}
          unread={centreUnreadCount(state.scheduleRuns, state.householdNotices)}
          bellOpen={bellOpen}
          onBack={backTo ? () => dispatch({ type: "SET_SECTION", payload: backTo }) : undefined}
          renderBellPanel={(bell) => (
            <NotificationsPopover
              anchorRef={bell}
              onClose={closeBell}
              go={openFromNotification}
              onSeeAll={() => {
                closeBell();
                dispatch({ type: "SET_SECTION", payload: "notifications" });
              }}
            />
          )}
        />
        <main className="app-content">
          <SectionContent section={state.section} />
        </main>
      </div>
      <HubDrawer
        open={menuOpen}
        onClose={() => setMenuOpen(false)}
        active={state.section}
        onNavigate={navigate}
      />
      <ToastContainer />
      <HubOverlay />
    </div>
  );
}
