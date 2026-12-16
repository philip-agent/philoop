// Single translation unit, no CRT. Host sets defaults after philoop_init.
#ifdef __cplusplus
extern "C" {
#endif
static float params[32];
float *philoop_init(int rate) {
    return setup(rate) ? params : (float *)-1;
}
unsigned long long philoop_tick(float rate, float left, float right) {
    tick(rate, params, &left, &right);
    unsigned lo, hi;
    __builtin_memcpy(&lo, &left, 4);
    __builtin_memcpy(&hi, &right, 4);
    return ((unsigned long long)hi << 32) | lo;
}
#ifdef __cplusplus
}
#endif
