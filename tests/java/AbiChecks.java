import java.lang.foreign.*;
import java.nio.file.Path;
import dev.velocore.ffi.*;
import static dev.velocore.ffi.VeloCoreNative.*;

/** Java 25 consumer of the generated FFM bindings, with independent ABI baselines. */
public final class AbiChecks {
	private static void status(int code) {
		if (code != VC_OK()) throw new AssertionError("Native status " + code);
	}
	private static void require(boolean condition, String message) {
		if (!condition) throw new AssertionError(message);
	}
	public static void main(String[] args) throws InterruptedException {
		System.load(Path.of(args[0]).toAbsolutePath().toString());
		require(vc_abi_version() == 4 && vc_snapshot_size() == 136, "ABI baseline");
		require(VcEngineOptions.sizeof() == 16 && VcSettings.sizeof() == 40 && VcRide.sizeof() == 48, "input baselines");
		require(VcGearConfig.sizeof() == 24 && VcRoleStatus.sizeof() == 8 && VcSnapshot.sizeof() == 136, "layout baselines");
		require(VcSnapshot.roles$offset() == 12 && VcSnapshot.power_watts$offset() == 48, "telemetry offsets");
		require(VcSnapshot.gear$offset() == 80 && VcSnapshot.gear_ratio$offset() == 88, "gear offsets");
		require(VcSnapshot.acknowledged_grade_percent$offset() == 128, "snapshot tail");
		try (Arena arena = Arena.ofConfined()) {
			MemorySegment options = VcEngineOptions.allocate(arena);
			status(vc_options_init(options, (int) VcEngineOptions.sizeof()));
			VcEngineOptions.flags(options, VC_SIMULATED());
			MemorySegment owner = arena.allocate(ValueLayout.ADDRESS);
			status(vc_create(options, owner));
			MemorySegment engine = owner.get(ValueLayout.ADDRESS, 0);
			try {
				MemorySegment settings = VcSettings.allocate(arena);
				status(vc_settings_init(settings, (int) VcSettings.sizeof()));
				VcSettings.control_mode(settings, (byte) 2);
				require(vc_set_settings(engine, settings) == VC_INVALID_ARGUMENT(), "reject unknown modes");
				VcSettings.control_mode(settings, (byte) VC_MODE_ERG());
				status(vc_set_settings(engine, settings));
				MemorySegment ratios = arena.allocateFrom(ValueLayout.JAVA_DOUBLE, 0.8, 1.3, 2.0);
				MemorySegment gears = VcGearConfig.allocate(arena);
				VcGearConfig.struct_size(gears, (int) VcGearConfig.sizeof());
				VcGearConfig.abi_version(gears, VC_ABI_VERSION());
				VcGearConfig.ratios(gears, ratios);
				VcGearConfig.count(gears, 3);
				VcGearConfig.starting_gear(gears, 2);
				status(vc_set_gears(engine, gears));
				status(vc_connect_bluetooth(engine, (byte) VC_ROLE_TRAINER(), arena.allocateFrom("trainer")));
				MemorySegment snapshot = VcSnapshot.allocate(arena);
				status(vc_snapshot_init(snapshot, (int) VcSnapshot.sizeof()));
				long deadline = System.nanoTime() + 5_000_000_000L;
				do {
					status(vc_snapshot(engine, snapshot));
					if (VcSnapshot.cadence_rpm(snapshot) == 90.0) break;
					Thread.sleep(10);
				} while (System.nanoTime() < deadline);
				require(VcSnapshot.cadence_rpm(snapshot) == 90.0, "simulated cadence crosses FFM");
				require(VcSnapshot.gear(snapshot) == 2 && VcSnapshot.gear_ratio(snapshot) == 1.3, "typed gears cross FFM");
				MemorySegment required = arena.allocate(ValueLayout.JAVA_LONG);
				require(vc_next_event(engine, MemorySegment.NULL, 0L, required) == VC_BUFFER_TOO_SMALL(), "event size query");
				long size = required.get(ValueLayout.JAVA_LONG, 0);
				MemorySegment event = arena.allocate(size);
				status(vc_next_event(engine, event, size, required));
				require(event.getString(0).contains("\"type\""), "event JSON");
			} finally {
				status(vc_destroy(owner));
				require(owner.get(ValueLayout.ADDRESS, 0).equals(MemorySegment.NULL), "destroy clears owner");
				status(vc_destroy(owner));
			}
		}
		System.out.println("VeloCore generated Java FFM ABI checks passed");
	}
}
