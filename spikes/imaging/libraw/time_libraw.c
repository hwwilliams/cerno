/* O-05 spike: times LibRaw on RAF files. Usage: time_libraw <file.raf>...
   Prints ms for open, unpack, full develop, half-size develop and thumbnail unpack. Throwaway code. */
#include <libraw/libraw.h>
#include <stdio.h>
#include <time.h>
static double now(void){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return t.tv_sec*1e3+t.tv_nsec/1e6;}
int main(int argc,char**argv){
  printf("LibRaw %s\n",libraw_version());
  printf("%-28s %8s %8s %10s %10s %8s\n","file","open","unpack","develop","dev_half","thumb");
  for(int i=1;i<argc;i++){
    double t0,o,u,d,h,th;int r;
    libraw_data_t*lr=libraw_init(0);
    t0=now();r=libraw_open_file(lr,argv[i]);o=now()-t0;if(r){printf("%s: open %s\n",argv[i],libraw_strerror(r));continue;}
    t0=now();r=libraw_unpack(lr);u=now()-t0;if(r){printf("%s: unpack %s\n",argv[i],libraw_strerror(r));continue;}
    lr->params.use_camera_wb=1;lr->params.output_bps=8;
    t0=now();r=libraw_dcraw_process(lr);d=now()-t0;if(r)printf("develop: %s\n",libraw_strerror(r));
    libraw_recycle(lr);
    libraw_open_file(lr,argv[i]);libraw_unpack(lr);lr->params.use_camera_wb=1;lr->params.half_size=1;
    t0=now();r=libraw_dcraw_process(lr);h=now()-t0;if(r)printf("half: %s\n",libraw_strerror(r));
    libraw_recycle(lr);
    libraw_open_file(lr,argv[i]);
    t0=now();r=libraw_unpack_thumb(lr);th=now()-t0;
    printf("%-28s %8.1f %8.1f %10.1f %10.1f %8.1f  thumb %dx%d\n",argv[i],o,u,d,h,th,lr->thumbnail.twidth,lr->thumbnail.theight);
    libraw_close(lr);
  }
}
