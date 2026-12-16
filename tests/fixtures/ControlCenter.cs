// Synthetic managed library. No Xiaomi binaries or hardware are needed.
namespace Demo {
    public class DeviceModelConfig {
        public static bool IsSubtitleTranscriptionSupported(string model) { return model == "A"; }
        public static bool IsNoiseReductionSupported(string model) { return model == "B"; }
        public static bool IsSmartTrackSupported(string model) { return model == "C"; }
        public static bool IsTouchpadInstallationGuideSupported(string model) { return model == "D"; }
        public static bool IsPortraitCenterSupported(string model) { return model == "E"; }
        public static bool IsNfcShareSupported(string model) { return model == "F"; }

#if EXTRA_CONTROL
        public static bool IsControlCenterSmartTrackSupported(string model) { return model == "G"; }
#endif
        public static bool IsUnknownSupported(int value) { return value > 3; }
        public bool IsInstanceSupported(string model) { return model == "instance"; }
        public static bool IsGuardedSupported(string model) {
            try { return model.Length > 5; } catch { return false; }
        }
        public static bool IsNotATarget(string model) { return model == "other"; }
    }
}
#if DUPLICATE
namespace Duplicate {
    class DeviceModelConfig {
        public static bool IsOtherSupported(string model) { return false; }
    }
}
#endif
