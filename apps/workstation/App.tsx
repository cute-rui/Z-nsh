import { ExposurePreview, FailedTask, ManualAlbum, ScannedRating, StoredAperture, StoredElapsed, StoredExposure, StoredFineTune, StoredFlash, StoredFocusMode, StoredFocusPoint, StoredFrameCap, StoredInterval, StoredIntervalEightFrames, StoredIntervalElevenFrames, StoredIntervalFiveFrames, StoredIntervalFourFrames, StoredIntervalFrames, StoredIntervalNineFrames, StoredIntervalRun, StoredIntervalSevenFrames, StoredIntervalSixFrames, StoredIntervalTenFrames, StoredIntervalThreeFrames, StoredIntervalTwelveFrames, StoredIntervalTwoFrames, StoredIso, StoredRecording, StoredSelfTimer, StoredShutter, StoredWhiteBalance } from "workstation-render";
import { Text, View, mount } from "nsh";
import { Window } from "nsh/desktop";

const preview = new ExposurePreview();
const shutterSpeed = new StoredShutter().text();
const aperture = new StoredAperture().text();
const whiteBalance = new StoredWhiteBalance().text();
const focusMode = new StoredFocusMode().text();
const iso = new StoredIso().text();
const fineTune = new StoredFineTune().text();
const focusPoint = new StoredFocusPoint().text();
const exposure = new StoredExposure().text();
const flash = new StoredFlash().text();
const elapsed = new StoredElapsed().text();
const selfTimer = new StoredSelfTimer().text();
const interval = new StoredInterval().text();
const frameCap = new StoredFrameCap().text();
const recording = new StoredRecording().text();
const intervalRun = new StoredIntervalRun().text();
const intervalFrames = new StoredIntervalFrames().text();
const intervalTwoFrames = new StoredIntervalTwoFrames().text();
const intervalThreeFrames = new StoredIntervalThreeFrames().text();
const intervalFourFrames = new StoredIntervalFourFrames().text();
const intervalFiveFrames = new StoredIntervalFiveFrames().text();
const intervalSixFrames = new StoredIntervalSixFrames().text();
const intervalSevenFrames = new StoredIntervalSevenFrames().text();
const intervalEightFrames = new StoredIntervalEightFrames().text();
const intervalNineFrames = new StoredIntervalNineFrames().text();
const intervalTenFrames = new StoredIntervalTenFrames().text();
const intervalElevenFrames = new StoredIntervalElevenFrames().text();
const intervalTwelveFrames = new StoredIntervalTwelveFrames().text();
const scanned = new ScannedRating();
const rating = scanned.text();
const styleId = scanned.styleId();
const caption = scanned.caption();
const author = scanned.author();
const headline = scanned.headline();
const rights = scanned.rights();
const subject = scanned.subject();
const protect = scanned.protect();
const label = scanned.label();
const captureTime = scanned.captureTime();
const gps = scanned.gps();
const crop = scanned.crop();
const adjust = scanned.adjust();
const albumNames = new ManualAlbum().text();
const task = new FailedTask();
const taskProgress = task.progress();
const taskBytes = task.bytes();
const taskRetries = task.retries();
const taskElapsed = task.elapsed();
const taskError = task.error();
const taskLine = task.line();

function App() {
  const channel = String(preview.channel());
  return (
    <Window id="main" title="Imaging workstation">
      <View class="flex-1 flex-row bg-background">
        <View class="w-56 border-r border-border p-3" role="region">
          <Text class="text-sm font-medium text-foreground">Folders</Text>
        </View>
        <View class="flex-1 p-3" role="region">
          <Text class="text-sm font-medium text-foreground">Grid</Text>
          {albumNames.map((name) => (
            <Text class="text-sm text-foreground">{name}</Text>
          ))}
        </View>
        <View class="w-72 border-l border-border p-3" role="region">
          <Text class="text-sm font-medium text-foreground">Edit</Text>
          <Text class="text-sm text-foreground">{channel}</Text>
          <Text class="text-sm text-foreground">{shutterSpeed}</Text>
          <Text class="text-sm text-foreground">{aperture}</Text>
          <Text class="text-sm text-foreground">{whiteBalance}</Text>
          <Text class="text-sm text-foreground">{focusMode}</Text>
          <Text class="text-sm text-foreground">{iso}</Text>
          <Text class="text-sm text-foreground">{fineTune}</Text>
          <Text class="text-sm text-foreground">{focusPoint}</Text>
          <Text class="text-sm text-foreground">{exposure}</Text>
          <Text class="text-sm text-foreground">{flash}</Text>
          <Text class="text-sm text-foreground">{elapsed}</Text>
          <Text class="text-sm text-foreground">{selfTimer}</Text>
          <Text class="text-sm text-foreground">{interval}</Text>
          <Text class="text-sm text-foreground">{frameCap}</Text>
          <Text class="text-sm text-foreground">{recording}</Text>
          <Text class="text-sm text-foreground">{intervalRun}</Text>
          <Text class="text-sm text-foreground">{intervalFrames}</Text>
          <Text class="text-sm text-foreground">{intervalTwoFrames}</Text>
          <Text class="text-sm text-foreground">{intervalThreeFrames}</Text>
          <Text class="text-sm text-foreground">{intervalFourFrames}</Text>
          <Text class="text-sm text-foreground">{intervalFiveFrames}</Text>
          <Text class="text-sm text-foreground">{intervalSixFrames}</Text>
          <Text class="text-sm text-foreground">{intervalSevenFrames}</Text>
          <Text class="text-sm text-foreground">{intervalEightFrames}</Text>
          <Text class="text-sm text-foreground">{intervalNineFrames}</Text>
          <Text class="text-sm text-foreground">{intervalTenFrames}</Text>
          <Text class="text-sm text-foreground">{intervalElevenFrames}</Text>
          <Text class="text-sm text-foreground">{intervalTwelveFrames}</Text>
          <Text class="text-sm text-foreground">{rating}</Text>
          <Text class="text-sm text-foreground">{styleId}</Text>
          <Text class="text-sm text-foreground">{caption}</Text>
          <Text class="text-sm text-foreground">{author}</Text>
          <Text class="text-sm text-foreground">{headline}</Text>
          <Text class="text-sm text-foreground">{rights}</Text>
          <Text class="text-sm text-foreground">{subject}</Text>
          <Text class="text-sm text-foreground">{protect}</Text>
          <Text class="text-sm text-foreground">{label}</Text>
          <Text class="text-sm text-foreground">{captureTime}</Text>
          <Text class="text-sm text-foreground">{gps}</Text>
          <Text class="text-sm text-foreground">{crop}</Text>
          <Text class="text-sm text-foreground">{adjust}</Text>
          <Text class="text-sm text-foreground">{taskProgress}</Text>
          <Text class="text-sm text-foreground">{taskBytes}</Text>
          <Text class="text-sm text-foreground">{taskRetries}</Text>
          <Text class="text-sm text-foreground">{taskElapsed}</Text>
          <Text class="text-sm text-foreground">{taskError}</Text>
          <Text class="text-sm text-foreground">{taskLine}</Text>
        </View>
      </View>
    </Window>
  );
}

mount(App);
