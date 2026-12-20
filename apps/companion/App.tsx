import { SyncPanel } from "sync-panel";
import { CloudSync, ManualAlbum, MockCamera, ScannedRating } from "companion-camera";
import { Text, View, mount, signal } from "nsh";
import { NavPage, NavStack, createNavStack } from "nsh/base";

const link = new MockCamera();
const scanned = new ScannedRating().text();
const albumNames = new ManualAlbum().text();

const cloud = new CloudSync();

function App() {
  const cameras = createNavStack(["cameras"]);
  const camera = signal("");
  const activity = signal("");
  const elapsedSeconds = signal("");
  const shot = signal("");
  const frames = signal("");
  const compensation = signal("");
  const iso = signal("");
  const shutterSpeed = signal("");
  const aperture = signal("");
  const whiteBalance = signal("");
  const whiteBalanceFineTune = signal("");
  const focusMode = signal("");
  const focusPoint = signal("");
  const selfTimer = signal("");
  const interval = signal("");
  const frameCap = signal("");
  const intervalFrames = signal("");
  const intervalRun = signal("");
  const preset = signal("");
  const flashCompensation = signal("");
  const press = () => {
    if (camera() === "") {
      camera.set(link.pair());
      activity.set(link.startRecording());
      elapsedSeconds.set(link.setElapsedSeconds());
      compensation.set(link.setCompensation());
      flashCompensation.set(link.setFlashCompensation());
      iso.set(link.setIso());
      shutterSpeed.set(link.setShutterSpeed());
      aperture.set(link.setAperture());
      whiteBalance.set(link.setWhiteBalance());
      whiteBalanceFineTune.set(link.setWhiteBalanceFineTune());
      focusMode.set(link.setFocusMode());
      focusPoint.set(link.setFocusPoint());
      selfTimer.set(link.setSelfTimer());
      interval.set(link.setInterval());
      frameCap.set(link.setFrameCap());
      intervalFrames.set(link.startAndCountIntervalFrame());
      preset.set(link.saveAndRecallPreset());
      focusMode.set(link.focusMode());
      aperture.set(link.aperture());
      shutterSpeed.set(link.shutterSpeed());
      iso.set(link.iso());
      elapsedSeconds.set(link.elapsedSeconds());
      compensation.set(link.compensation());
      flashCompensation.set(link.flashCompensation());
      activity.set(link.recording());
      whiteBalance.set(link.whiteBalance());
      whiteBalanceFineTune.set(link.whiteBalanceFineTune());
      focusPoint.set(link.focusPoint());
      selfTimer.set(link.selfTimer());
      interval.set(link.interval());
      frameCap.set(link.frameCap());
      intervalFrames.set(link.intervalFrames());
      intervalRun.set(link.intervalRun());
      frames.set(link.burst());
      return;
    }
    shot.set(link.shutter());
  };
  return (
      <SyncPanel bridge={cloud}>
    <NavStack class="flex-1" state={cameras}>
      {() => (
        <NavPage
          class="flex-1 bg-background"
          header={
            <View class="px-3 py-3">
              <Text class="text-lg font-semibold text-foreground">Camera list</Text>
            </View>
          }
          title="Camera list"
        >
          <View class="flex-1 items-center justify-center gap-2 px-6">
            <Text class="text-base text-foreground">{scanned.rating}</Text>
            {scanned.protect === "" ? null : (
              <Text class="text-base text-foreground">{scanned.protect}</Text>
            )}
            {albumNames.map((name) => (
              <Text class="text-base text-foreground">{name}</Text>
            ))}
            {camera() === "" ? (
              <Text class="text-base text-foreground">No camera is paired.</Text>
            ) : (
              <Text class="text-base text-foreground">{camera()}</Text>
            )}
            {activity() === "" ? null : (
              <Text class="text-base text-foreground">{activity()}</Text>
            )}
            {elapsedSeconds() === "" ? null : (
              <Text class="text-base text-foreground">{elapsedSeconds()}</Text>
            )}
            {compensation() === "" ? null : (
              <Text class="text-base text-foreground">{compensation()}</Text>
            )}
            {iso() === "" ? null : <Text class="text-base text-foreground">{iso()}</Text>}
            {shutterSpeed() === "" ? null : (
              <Text class="text-base text-foreground">{shutterSpeed()}</Text>
            )}
            {aperture() === "" ? null : (
              <Text class="text-base text-foreground">{aperture()}</Text>
            )}
            {whiteBalance() === "" ? null : (
              <Text class="text-base text-foreground">{whiteBalance()}</Text>
            )}
            {whiteBalanceFineTune() === "" ? null : (
              <Text class="text-base text-foreground">{whiteBalanceFineTune()}</Text>
            )}
            {focusMode() === "" ? null : (
              <Text class="text-base text-foreground">{focusMode()}</Text>
            )}
            {focusPoint() === "" ? null : (
              <Text class="text-base text-foreground">{focusPoint()}</Text>
            )}
            {selfTimer() === "" ? null : (
              <Text class="text-base text-foreground">{selfTimer()}</Text>
            )}
            {interval() === "" ? null : (
              <Text class="text-base text-foreground">{interval()}</Text>
            )}
            {frameCap() === "" ? null : (
              <Text class="text-base text-foreground">{frameCap()}</Text>
            )}
            {intervalFrames() === "" ? null : (
              <Text class="text-base text-foreground">{intervalFrames()}</Text>
            )}
            {intervalRun() === "" ? null : (
              <Text class="text-base text-foreground">{intervalRun()}</Text>
            )}
            {preset() === "" ? null : (
              <Text class="text-base text-foreground">{preset()}</Text>
            )}
            {flashCompensation() === "" ? null : (
              <Text class="text-base text-foreground">{flashCompensation()}</Text>
            )}
            {frames() === "" ? null : <Text class="text-base text-foreground">{frames()}</Text>}
            {shot() === "" ? null : <Text class="text-base text-foreground">{shot()}</Text>}
            <View class="rounded-lg border border-border px-3 py-3" onPress={press} role="button">
              <Text class="text-base text-foreground">{camera() === "" ? "Pair" : "Shutter"}</Text>
            </View>
          </View>
        </NavPage>
      )}
    </NavStack>
      </SyncPanel>
  );
}

mount(App);
