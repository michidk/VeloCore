import java.lang.foreign.*;
import java.lang.invoke.MethodHandle;
import java.nio.file.Path;
import java.util.HashMap;
import java.util.Map;

/** Dependency-free Java 25 FFM consumer of the public C ABI. */
@SuppressWarnings("restricted")
public final class AbiChecks {
	private static final Map<String, MethodHandle> CALLS = new HashMap<>();
	private static final Linker LINKER = Linker.nativeLinker();
	private static SymbolLookup library;

	private static void bind(String name, MemoryLayout result, MemoryLayout... args) {
		CALLS.put(name, LINKER.downcallHandle(library.findOrThrow(name), FunctionDescriptor.of(result, args)));
	}
	private static Object call(String name, Object... args) throws Throwable { return CALLS.get(name).invokeWithArguments(args); }
	private static void status(String name, Object... args) throws Throwable {
		int code = (int) call(name, args);
		if (code != 0) throw new AssertionError(name + ": status " + code);
	}
	private static MemorySegment initialized(Arena arena, String name, int size) throws Throwable {
		MemorySegment data = arena.allocate(size, 8);
		status(name, data, size);
		return data;
	}
	private static void require(boolean condition, String message) {
		if (!condition) throw new AssertionError(message);
	}
	public static void main(String[] args) throws Throwable {
		try (Arena arena = Arena.ofConfined()) {
			library = SymbolLookup.libraryLookup(Path.of(args[0]), arena);
			bind("vc_abi_version", ValueLayout.JAVA_INT);
			bind("vc_snapshot_size", ValueLayout.JAVA_LONG);
			require((int) call("vc_abi_version") == 4 && (long) call("vc_snapshot_size") == 136, "ABI baseline");
			for (String name : new String[] {"vc_options_init", "vc_snapshot_init", "vc_settings_init"})
				bind(name, ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.JAVA_INT);
			for (String name : new String[] {"vc_create", "vc_snapshot", "vc_set_gears", "vc_set_settings"})
				bind(name, ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS);
			bind("vc_destroy", ValueLayout.JAVA_INT, ValueLayout.ADDRESS);
			bind("vc_connect_bluetooth", ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.JAVA_BYTE, ValueLayout.ADDRESS);
			bind("vc_next_event", ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS);
			MemorySegment options = initialized(arena, "vc_options_init", 16);
			options.set(ValueLayout.JAVA_INT, 8, 1);
			MemorySegment owner = arena.allocate(ValueLayout.ADDRESS);
			status("vc_create", options, owner);
			MemorySegment engine = owner.get(ValueLayout.ADDRESS, 0);
			try {
				MemorySegment settings = initialized(arena, "vc_settings_init", 40);
				settings.set(ValueLayout.JAVA_BYTE, 11, (byte) 2);
				require((int) call("vc_set_settings", engine, settings) == -1, "reject unknown modes");
				settings.set(ValueLayout.JAVA_BYTE, 11, (byte) 1);
				status("vc_set_settings", engine, settings);
				MemorySegment ratios = arena.allocateFrom(ValueLayout.JAVA_DOUBLE, 0.8, 1.3, 2.0);
				MemorySegment gears = arena.allocate(24, 8);
				gears.set(ValueLayout.JAVA_INT, 0, 24);
				gears.set(ValueLayout.JAVA_INT, 4, 4);
				gears.set(ValueLayout.ADDRESS, 8, ratios);
				gears.set(ValueLayout.JAVA_INT, 16, 3);
				gears.set(ValueLayout.JAVA_INT, 20, 2);
				status("vc_set_gears", engine, gears);
				status("vc_connect_bluetooth", engine, (byte) 0, arena.allocateFrom("trainer"));
				MemorySegment snapshot = initialized(arena, "vc_snapshot_init", 136);
				long deadline = System.nanoTime() + 5_000_000_000L;
				do {
					status("vc_snapshot", engine, snapshot);
					if (snapshot.get(ValueLayout.JAVA_DOUBLE, 56) == 90.0) break;
					Thread.sleep(10);
				} while (System.nanoTime() < deadline);
				require(snapshot.get(ValueLayout.JAVA_DOUBLE, 56) == 90.0, "simulated cadence crosses FFM");
				require(snapshot.get(ValueLayout.JAVA_INT, 80) == 2 && snapshot.get(ValueLayout.JAVA_DOUBLE, 88) == 1.3, "typed gear layout");
				MemorySegment required = arena.allocate(ValueLayout.JAVA_LONG);
				require((int) call("vc_next_event", engine, MemorySegment.NULL, 0L, required) == 2, "event size query");
				long size = required.get(ValueLayout.JAVA_LONG, 0);
				MemorySegment event = arena.allocate(size);
				status("vc_next_event", engine, event, size, required);
				require(event.getString(0).contains("\"type\""), "event JSON");
			} finally {
				status("vc_destroy", owner);
				require(owner.get(ValueLayout.ADDRESS, 0).equals(MemorySegment.NULL), "destroy clears owner");
				status("vc_destroy", owner);
			}
		}
		System.out.println("VeloCore Java FFM ABI checks passed");
	}
}
