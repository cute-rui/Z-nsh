package org.znsh.radio;

/** The UI supplies its current language, which may differ from Android's. */
final class AppText {
    private static volatile String language = "English";

    static void select(String value) {
        if ("English".equals(value) || "中文".equals(value) || "日本語".equals(value)) {
            language = value;
        }
    }

    static String text(String english, String chinese, String japanese) {
        String selected = language;
        return "中文".equals(selected) ? chinese : "日本語".equals(selected) ? japanese : english;
    }

    private AppText() {}
}
