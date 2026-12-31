# The engine calls nothing back in Java; only these native methods are looked up by name.
-keepclasseswithmembernames class app.twintunnel.Native { native <methods>; }
