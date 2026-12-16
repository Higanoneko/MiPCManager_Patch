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
#if DEVICE_CONTROLS
        public static bool IsDriverScanSupported(string model) { return model == "H"; }
        public static bool IsDriverManagementSupported(string model) { return model == "I"; }
        public static bool IsBiosUpdateSupported(string model) { return model == "J"; }
        public static bool IsBatteryPerformanceSupported(string model) { return model == "K"; }
        public static bool IsPerformanceModeSupported(string model) { return model == "L"; }
        public static bool IsSceneSmartPowerSavingSupported(string model) { return model == "M"; }
        public static bool IsTurboEngineSupported(string model) { return model == "N"; }
        public static bool IsLowBatteryReminderSupported(string model) { return model == "O"; }
        public static bool IsPowerNotificationSupported(string model) { return model == "P"; }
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
