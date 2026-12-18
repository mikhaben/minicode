import { useEffect, useRef, useState } from "react";
import {
  ScrollView,
  View,
  StyleSheet,
  useWindowDimensions,
} from "react-native";
import { KeyboardStickyView } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import type { NativeStackScreenProps } from "@react-navigation/native-stack";
import type { Routes } from "../app/linking";
import { Composer } from "../composer/Composer";
import { UsageStage } from "./UsageStage";
import { BriefStage } from "./BriefStage";
import { FlightsStage } from "./FlightsStage";
import { useMinibot } from "@minicode/minibot/demoReact";
import { colors, themed } from "../theme/tokens";
import { PreviewTag } from "../ui/PreviewTag";
const cards = ["usage", "brief", "flights"] as const;
export function CardsScreen(props: NativeStackScreenProps<Routes, "Cards">) {
  return <CardsPager key={props.route.params.card} {...props} />;
}
function CardsPager({
  route,
  navigation,
}: NativeStackScreenProps<Routes, "Cards">) {
  const preview = useMinibot(state => state.preview);
  const { width } = useWindowDimensions();
  const [dockHeight, setDockHeight] = useState(60);
  const [active, setActive] = useState(cards.indexOf(route.params.card));
  const pager = useRef<ScrollView>(null);
  const inset = useSafeAreaInsets();
  useEffect(() => {
    const index = cards.indexOf(route.params.card);
    pager.current?.scrollTo({ x: index * width, animated: false });
  }, [route.params.card, width]);
  return (
    <View style={styles.screen}>
      <View style={[styles.header, { paddingTop: Math.max(54, inset.top) }]}>
        {cards.map((card, index) => (
          <View
            key={card}
            accessible
            accessibilityLabel={"Card " + (index + 1) + ": " + card}
            accessibilityState={{ selected: active === index }}
            style={[styles.dot, active === index && styles.selected]}
          />
        ))}
      </View>
      <ScrollView
        ref={pager}
        testID="cards-pager"
        horizontal
        pagingEnabled
        bounces={false}
        showsHorizontalScrollIndicator={false}
        contentOffset={{ x: cards.indexOf(route.params.card) * width, y: 0 }}
        onMomentumScrollEnd={(e) =>
          setActive(
            Math.max(
              0,
              Math.min(2, Math.round(e.nativeEvent.contentOffset.x / width)),
            ),
          )
        }
      >
        {[UsageStage, BriefStage, FlightsStage].map((Stage, index) => (
          <ScrollView
            key={cards[index]}
            style={{ width }}
            contentContainerStyle={[styles.page, { paddingBottom: dockHeight + 70 }]}
          >
            <Stage />
            <PreviewTag message={preview.message} />
          </ScrollView>
        ))}
      </ScrollView>
      <KeyboardStickyView
        onLayout={e => setDockHeight(e.nativeEvent.layout.height)}
        style={[styles.dock, { bottom: Math.max(28, inset.bottom) }]}
        offset={{ closed: 0, opened: Math.max(28, inset.bottom) - 8 }}
      >
        <Composer
          placeholder="Ask about this card"
          onSent={() => navigation.popTo("Home")}
        />
      </KeyboardStickyView>
    </View>
  );
}
const styles = themed(() => StyleSheet.create({
  screen: { flex: 1 },
  header: {
    paddingHorizontal: 14,
    paddingBottom: 6,
    flexDirection: "row",
    gap: 6,
    justifyContent: "center",
  },
  dot: {
    width: 7,
    height: 7,
    borderRadius: 999,
    backgroundColor: colors.line2,
  },
  selected: { width: 22, backgroundColor: colors.ink },
  page: { paddingTop: 10, paddingHorizontal: 16 },
  dock: { position: "absolute", left: 10, right: 10 },
}));
