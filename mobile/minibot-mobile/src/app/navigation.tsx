import { createNativeStackNavigator } from "@react-navigation/native-stack";
import { createNavigationContainerRef } from "@react-navigation/native";
import type { Routes } from "./linking";
import { colors, themed } from "../theme/tokens";
export const Stack = createNativeStackNavigator<Routes>();
export const navigation = createNavigationContainerRef<Routes>();
export const screenOptions = themed(() => ({
  headerShown: false,
  fullScreenGestureEnabled: true,
  animation: "default",
  contentStyle: { backgroundColor: colors.canvas },
} as const));
