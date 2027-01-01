import { MotionConfig } from "motion/react";
import { Layout } from "./components/app/Layout";
import { QuitUnsavedNoticesDialog } from "./components/app/QuitUnsavedNoticesDialog";

function App() {
  // "user" drops transform and layout animations when Windows has animations turned off.
  return (
    <MotionConfig reducedMotion="user">
      <Layout />
      <QuitUnsavedNoticesDialog />
    </MotionConfig>
  );
}

export default App;
