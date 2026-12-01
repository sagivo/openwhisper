# Keep UniFFI's JNI entry points — they are looked up by name from C.
-keep class uniffi.** { *; }
-keep class jni.** { *; }
