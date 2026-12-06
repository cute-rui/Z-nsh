import { Text, View, mount } from "nsh";
import { NavPage, NavStack, createNavStack } from "nsh/base";

function App() {
  const cameras = createNavStack(["cameras"]);
  return (
    <NavStack class="flex-1" state={cameras}>
      {() => (
        <NavPage
          class="flex-1 bg-background"
          header={
            <View class="px-4 py-3">
              <Text class="text-lg font-semibold text-foreground">Camera list</Text>
            </View>
          }
          title="Camera list"
        >
          <View class="flex-1 items-center justify-center px-6">
            <Text class="text-base text-foreground">No camera is paired.</Text>
          </View>
        </NavPage>
      )}
    </NavStack>
  );
}

mount(App);
