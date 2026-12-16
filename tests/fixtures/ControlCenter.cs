// Synthetic managed library. No Xiaomi binaries or hardware are needed.
namespace Demo {
    public class DeviceModelConfig {
        public static bool IsCaptionsSupported(string model) { return model == "A"; }
        public static bool IsNoiseReductionSupported(string model) { return model == "B"; }
        public static bool IsTrackingSupported(string model) { return model == "C"; }
        public static bool IsRecordingSupported(string model) { return model == "D"; }
        public static bool IsCameraSupported(string model) { return model == "E"; }
        public static bool IsNfcShareSupported(string model) { return model == "F"; }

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
